'use client';

import { useCallback } from 'react';
import { useAdminQuery } from '@/shared/hooks/use-admin-query';
import { useDashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';
import Link from 'next/link';
import {
  getWorkflow,
  listWorkflowExecutions,
  listWorkflowVersions
} from '../api/workflows';
import { WorkflowStepEditor } from '../components/workflow-step-editor';
import { ExecutionHistory } from '../components/execution-history';
import { VersionHistory } from '../components/version-history';

export default function WorkflowDetailPage({ id }: { id: string }) {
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
  const { result } = useAdminQuery(load);
  if (result.status === 'loading')
    return <p role='status'>Loading workflow…</p>;
  if (result.status === 'error') return <p role='alert'>{result.message}</p>;
  const details = result.data;

  if (!details || !opts) {
    return (
      <div className='text-muted-foreground py-16 text-center'>
        Workflow not found.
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
          <Link
            href={`/dashboard/workflows/${id}/edit`}
            className='hover:bg-muted rounded border px-3 py-1.5 text-sm'
          >
            Edit
          </Link>
          <span
            className={`rounded-full px-2 py-1 text-xs font-medium ${statusClass(workflow.status)}`}
          >
            {workflow.status}
          </span>
        </div>
      </div>

      <div className='grid grid-cols-3 gap-4 text-sm'>
        <div className='rounded border p-3'>
          <div className='text-muted-foreground'>Trigger</div>
          <div className='mt-1 font-mono text-xs'>
            {(workflow.triggerConfig as { type?: string }).type ?? 'unknown'}
          </div>
        </div>
        <div className='rounded border p-3'>
          <div className='text-muted-foreground'>Steps</div>
          <div className='mt-1 font-semibold'>{workflow.steps.length}</div>
        </div>
        <div className='rounded border p-3'>
          <div className='text-muted-foreground'>Failures</div>
          <div className='mt-1 font-semibold'>{workflow.failureCount}</div>
        </div>
      </div>

      <section>
        <h2 className='mb-3 text-lg font-semibold'>Steps</h2>
        <WorkflowStepEditor
          workflowId={id}
          steps={workflow.steps}
          opts={opts}
        />
      </section>

      <section>
        <h2 className='mb-3 text-lg font-semibold'>Execution History</h2>
        <ExecutionHistory executions={executions} />
      </section>

      <section>
        <h2 className='mb-3 text-lg font-semibold'>Version History</h2>
        <VersionHistory workflowId={id} versions={versions} opts={opts} />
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
