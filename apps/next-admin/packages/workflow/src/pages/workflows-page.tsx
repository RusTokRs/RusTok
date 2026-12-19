'use client';

import { useCallback } from 'react';
import { useAdminQuery } from '@/shared/hooks/use-admin-query';
import { useDashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';
import { listWorkflows, listWorkflowTemplates } from '../api/workflows';
import { TemplateGallery } from '../components/template-gallery';
import { WorkflowsTable } from '../components/workflows-table';
import { ModuleUnavailable } from '@/shared/ui/module-unavailable';

export default function WorkflowsPage() {
  const { scope, graphqlScope: opts } = useDashboardSessionScope();
  const load = useCallback(async () => {
    if (!opts) throw new Error('Sign in to view workflows.');
    return Promise.allSettled([
      listWorkflows(opts),
      listWorkflowTemplates(opts)
    ]);
  }, [opts]);
  const { result } = useAdminQuery(load);
  if (result.status === 'loading')
    return <p role='status'>Loading workflows…</p>;
  if (result.status === 'error') return <p role='alert'>{result.message}</p>;
  if (!scope || !opts) return null;
  const [workflows, templates] = result.data;
  if (workflows.status === 'rejected') {
    return (
      <ModuleUnavailable
        title='Workflow module is unavailable'
        description={
          workflows.reason instanceof Error
            ? workflows.reason.message
            : 'Could not load workflows.'
        }
      />
    );
  }

  return (
    <div className='space-y-6'>
      <div className='space-y-4'>
        <WorkflowsTable
          data={workflows.value}
          layoutKey={JSON.stringify([
            'next-admin',
            scope.tenantId,
            scope.actorId,
            'workflow-list'
          ])}
        />
      </div>

      {templates.status === 'rejected' && (
        <p role='alert'>Workflow templates could not be loaded.</p>
      )}
      {templates.status === 'fulfilled' && templates.value.length > 0 && (
        <section className='bg-card border-border rounded-xl border p-6 shadow-sm'>
          <TemplateGallery templates={templates.value} opts={opts} />
        </section>
      )}
    </div>
  );
}
