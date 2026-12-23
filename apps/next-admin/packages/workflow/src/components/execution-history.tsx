'use client';
import { useTranslations } from '@rustok/next-fluent/client';

import * as React from 'react';
import { useAdminQuery } from '@/shared/hooks/use-admin-query';
import { Button } from '@/shared/ui/shadcn/button';
import { Textarea } from '@/shared/ui/shadcn/textarea';
import {
  pendingWait,
  signalWorkflow,
  cancelExecution,
  closeInterrupted,
  type GqlOpts
} from '../api/workflows';
import type { ColumnDef, StockFeatures } from '@tanstack/react-table';
import type { WorkflowExecution } from '../api/workflows';
import { DataTableColumnHeader } from '@/widgets/data-table/data-table-column-header';
import { DataTableShell } from '@/widgets/data-table/data-table-shell';

export const EXECUTION_STATUS_OPTIONS = [
  { label: 'Completed', value: 'COMPLETED' },
  { label: 'Failed', value: 'FAILED' },
  { label: 'Running', value: 'RUNNING' },
  { label: 'Cancelled', value: 'CANCELLED' },
  { label: 'Reconciliation required', value: 'RECONCILIATION_REQUIRED' },
  { label: 'Timed out', value: 'TIMED_OUT' }
];

export function statusClass(status: string): string {
  switch (status) {
    case 'COMPLETED':
      return 'bg-emerald-50 text-emerald-700 dark:bg-emerald-900/30 dark:text-emerald-400';
    case 'FAILED':
      return 'bg-destructive/10 text-destructive';
    case 'RUNNING':
      return 'bg-primary/10 text-primary';
    case 'TIMED_OUT':
      return 'bg-orange-50 text-orange-700 dark:bg-orange-900/30 dark:text-orange-400';
    default:
      return 'bg-muted text-muted-foreground';
  }
}

export const executionColumns: ColumnDef<
  StockFeatures,
  WorkflowExecution,
  any
>[] = [
  {
    id: 'status',
    accessorKey: 'status',
    header: ({ column }) => (
      <DataTableColumnHeader column={column} title='Status' />
    ),
    cell: ({ row }) => {
      const status = row.original.status;
      return (
        <span
          className={`inline-flex items-center rounded-full px-2.5 py-0.5 text-xs font-semibold ${statusClass(status)}`}
        >
          {status}
        </span>
      );
    },
    enableColumnFilter: true,
    meta: {
      label: 'Status',
      variant: 'select',
      options: EXECUTION_STATUS_OPTIONS
    }
  },
  {
    id: 'startedAt',
    accessorKey: 'startedAt',
    header: ({ column }) => (
      <DataTableColumnHeader column={column} title='Started' />
    ),
    cell: ({ row }) => (
      <span className='text-muted-foreground text-xs'>
        {new Date(row.original.startedAt).toLocaleString()}
      </span>
    ),
    meta: {
      label: 'Started'
    }
  },
  {
    id: 'completedAt',
    accessorKey: 'completedAt',
    header: ({ column }) => (
      <DataTableColumnHeader column={column} title='Completed' />
    ),
    cell: ({ row }) => (
      <span className='text-muted-foreground text-xs'>
        {row.original.completedAt
          ? new Date(row.original.completedAt).toLocaleString()
          : '—'}
      </span>
    ),
    meta: {
      label: 'Completed'
    }
  },
  {
    id: 'steps',
    header: 'Steps',
    cell: ({ row }) => (
      <span className='text-muted-foreground text-sm'>
        {row.original.stepExecutions.length}
      </span>
    )
  },
  {
    id: 'error',
    accessorKey: 'error',
    header: ({ column }) => (
      <DataTableColumnHeader column={column} title='Error' />
    ),
    cell: ({ row }) => (
      <span className='text-destructive line-clamp-1 max-w-xs text-xs'>
        {row.original.error ?? '—'}
      </span>
    ),
    meta: {
      label: 'Error'
    }
  }
];

interface ExecutionHistoryProps {
  executions: WorkflowExecution[];
  opts: GqlOpts;
  reload: () => void;
}

export function ExecutionHistory({
  executions,
  opts,
  reload
}: ExecutionHistoryProps) {
  const t = useTranslations('workflow');
  const columns = React.useMemo<
    ColumnDef<StockFeatures, WorkflowExecution, any>[]
  >(
    () => [
      ...executionColumns,
      {
        id: 'details',
        header: 'Execution',
        cell: ({ row }) => (
          <details>
            <summary>{row.original.id}</summary>
            <ol>
              {row.original.stepExecutions.map((step) => (
                <li key={step.id}>
                  {step.stepId} · {step.status} {step.error}
                </li>
              ))}
            </ol>
            {['RUNNING', 'RECONCILIATION_REQUIRED', 'FAILED'].includes(
              row.original.status
            ) && (
              <ExecutionControls
                reviewing={row.original.status !== 'RUNNING'}
                executionId={row.original.id}
                opts={opts}
                refresh={reload}
              />
            )}
          </details>
        )
      }
    ],
    [opts, reload]
  );
  if (executions.length === 0) {
    return <p className='text-muted-foreground text-sm'>{t('emptyRuns')}</p>;
  }

  return (
    <DataTableShell
      clientPagination
      getRowId={(execution) => execution.id}
      data={executions}
      columns={columns}
      defaultPageSize={10}
      debounceMs={300}
    />
  );
}

function ExecutionControls({
  reviewing,
  executionId,
  opts,
  refresh
}: {
  reviewing: boolean;
  executionId: string;
  opts: GqlOpts;
  refresh: () => void;
}) {
  const t = useTranslations('workflow');
  const [evidence, setEvidence] = React.useState('');
  const [fenced, setFenced] = React.useState(false);
  const [inspect, setInspect] = React.useState(false);
  const [payload, setPayload] = React.useState('{}');
  const [busy, start] = React.useTransition();
  const [error, setError] = React.useState('');
  const load = React.useCallback(
    async () => (inspect ? pendingWait(executionId, opts) : null),
    [executionId, opts, inspect]
  );
  const { result, reload } = useAdminQuery(load, {
    retainResultOnReload: false
  });
  const run = (send: () => Promise<void>) =>
    start(async () => {
      setError('');
      try {
        await send();
        refresh();
        reload();
      } catch (e) {
        setError(e instanceof Error ? e.message : 'Action failed');
      }
    });
  if (!inspect)
    return (
      <Button onClick={() => setInspect(true)}>
        {reviewing ? t('review') : t('inspect')}
      </Button>
    );
  if (result.status === 'error') return <p role='alert'>{result.message}</p>;
  if (result.status !== 'ready' || !result.data)
    return <p role='status'>Loading…</p>;
  const { wait, canManage, review } = result.data;
  if (reviewing) {
    if (!review) return <p>{t('noReview')}</p>;
    if (!review.pending)
      return (
        <p>
          {review.actor_id} · {review.closed_at}
        </p>
      );
    if (!canManage) return <p>{t('noReview')}</p>;
    const size = new TextEncoder().encode(evidence.trim()).length;
    return (
      <div className='space-y-2'>
        <label>
          {t('evidence')}
          <Textarea
            value={evidence}
            onChange={(e) => setEvidence(e.target.value)}
          />
        </label>
        <label>
          <input
            type='checkbox'
            checked={fenced}
            onChange={(e) => setFenced(e.target.checked)}
          />{' '}
          {t('attest')}
        </label>
        <Button
          variant='destructive'
          disabled={busy || !fenced || size < 32 || size > 2048}
          onClick={() =>
            run(() => closeInterrupted(executionId, evidence, fenced, opts))
          }
        >
          {t('closeRun')}
        </Button>
        {error && <p role='alert'>{error}</p>}
      </div>
    );
  }
  return (
    <div className='space-y-2'>
      <p>{wait?.signal ?? wait?.wake_at ?? t('noWait')}</p>
      {canManage && wait?.signal && (
        <>
          <Textarea
            aria-label='Signal payload (JSON)'
            value={payload}
            onChange={(e) => setPayload(e.target.value)}
          />
          <Button
            disabled={busy}
            onClick={() =>
              run(() => signalWorkflow(executionId, wait, payload, opts))
            }
          >
            {t('signal')}
          </Button>
        </>
      )}
      {canManage && (
        <Button
          disabled={busy}
          variant='destructive'
          onClick={() => {
            if (window.confirm(t('confirm')))
              run(() => cancelExecution(executionId, opts));
          }}
        >
          {t('cancel')}
        </Button>
      )}
      {error && <p role='alert'>{error}</p>}
    </div>
  );
}
