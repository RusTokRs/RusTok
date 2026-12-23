'use client';
import { useTranslations } from '@rustok/next-fluent/client';

import { useCallback } from 'react';
import { useAdminQuery } from '@/shared/hooks/use-admin-query';
import { useDashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';
import {
  getWorkflow,
  listWorkflowExecutions,
  listWorkflowVersions
} from '../api/workflows';
import { ExecutionHistory } from '../components/execution-history';

export default function WorkflowDetailPage({ id }: { id: string }) {
  const t = useTranslations('workflow');
  const { graphqlScope: opts } = useDashboardSessionScope();
  const load = useCallback(async () => {
    if (!opts) throw new Error('Sign in to view workflows.');
    const workflow = await getWorkflow(id, opts);
    if (!workflow) return null;
    const [executions, versions] = await Promise.all([
      listWorkflowExecutions(id, opts),
      listWorkflowVersions(id, opts)
    ]);
    return { workflow, executions, versions };
  }, [id, opts]);
  const { result, reload } = useAdminQuery(load);
  if (result.status === 'loading')
    return <p role='status'>Loading workflow…</p>;
  if (result.status === 'error') return <p role='alert'>{result.message}</p>;
  const details = result.data;

  if (!details || !opts) {
    return (
      <div className='text-muted-foreground py-16 text-center'>
        {t('missing')}
      </div>
    );
  }

  const { workflow, executions, versions } = details;

  return (
    <div className='space-y-6'>
      <div className='flex items-start justify-between'>
        <div>
          <h1 className='text-2xl font-bold'>{workflow.name}</h1>
          {workflow.description && (
            <p className='text-muted-foreground mt-1'>{workflow.description}</p>
          )}
        </div>
        <div className='flex gap-2'>
          <span
            className={`rounded-full px-2 py-1 text-xs font-medium ${statusClass(workflow.status)}`}
          >
            {workflow.status}
          </span>
        </div>
      </div>

      <div className='grid grid-cols-3 gap-4 text-sm'>
        <div className='rounded border p-3'>
          <div className='text-muted-foreground'>{t('trigger')}</div>
          <div className='mt-1 font-mono text-xs'>
            {(workflow.triggerConfig as { type?: string }).type ?? 'unknown'}
          </div>
        </div>
        <div className='rounded border p-3'>
          <div className='text-muted-foreground'>{t('steps')}</div>
          <div className='mt-1 font-semibold'>{workflow.steps.length}</div>
        </div>
        <div className='rounded border p-3'>
          <div className='text-muted-foreground'>{t('failures')}</div>
          <div className='mt-1 font-semibold'>{workflow.failureCount}</div>
        </div>
      </div>

      <section>
        <h2 className='mb-3 text-lg font-semibold'>{t('steps')}</h2>
        <ol>
          {workflow.steps.map((step) => (
            <li key={step.id}>
              {step.position} · {step.stepType} · {step.onError}
            </li>
          ))}
        </ol>
      </section>

      <section>
        <h2 className='mb-3 text-lg font-semibold'>{t('runs')}</h2>
        <ExecutionHistory executions={executions} opts={opts} reload={reload} />
      </section>

      <section>
        <h2 className='mb-3 text-lg font-semibold'>{t('versions')}</h2>
        <ol>
          {versions.map((v) => (
            <li key={v.version}>
              v{v.version} · {v.createdAt}
            </li>
          ))}
        </ol>
      </section>
    </div>
  );
}

function statusClass(status: string): string {
  switch (status) {
    case 'ACTIVE':
      return 'bg-green-100 text-green-700';
    case 'PAUSED':
      return 'bg-yellow-100 text-yellow-700';
    case 'ARCHIVED':
      return 'bg-gray-100 text-gray-500';
    default:
      return 'bg-blue-100 text-blue-700';
  }
}
