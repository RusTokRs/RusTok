'use client';

import { useCallback, useMemo, useState } from 'react';
import type { ColumnDef, StockFeatures } from '@tanstack/react-table';
import { useFormatter, useTranslations } from '@rustok/next-fluent/client';
import { useAdminQuery } from '@/shared/hooks/use-admin-query';
import { Button } from '@/shared/ui/shadcn/button';
import { DataTableShell } from '@/widgets/data-table/data-table-shell';
import { DataTableCursorPagination } from '@/widgets/data-table/data-table-pagination';
import {
  loadRoleAssignmentHistory,
  type AssignmentHistoryEntry,
  type HistoryRole
} from '../api/assignment-history';

function RoleLabel({ role }: { role: HistoryRole }) {
  return <code title={role.id}>{role.slug}</code>;
}

export function AssignmentHistory({
  tenantId,
  tenantSlug,
  expectedSessionId
}: {
  tenantId: string;
  tenantSlug: string;
  expectedSessionId: string;
}) {
  const t = useTranslations('rbac');
  const formatter = useFormatter();
  const [cursors, setCursors] = useState<(string | null)[]>([null]);
  const after = cursors.at(-1) ?? null;
  const load = useCallback(
    () =>
      loadRoleAssignmentHistory(
        { tenantId, tenantSlug, expectedSessionId },
        after
      ),
    [tenantId, tenantSlug, expectedSessionId, after]
  );
  const { result, reload } = useAdminQuery(load, {
    retainResultOnReload: false
  });
  const page = result.status === 'ready' ? result.data : null;
  const next = page?.nextAfter;
  const columns = useMemo<
    ColumnDef<StockFeatures, AssignmentHistoryEntry, unknown>[]
  >(
    () => [
      {
        id: 'time',
        header: t('history-time'),
        cell: ({ row }) => (
          <time
            dateTime={row.original.occurredAt}
            title={row.original.occurredAt}
          >
            {formatter.dateTime(Date.parse(row.original.occurredAt), {
              dateStyle: 'medium',
              timeStyle: 'medium',
              timeZone: 'UTC'
            })}
          </time>
        )
      },
      {
        id: 'actor',
        header: t('history-actor'),
        cell: ({ row }) => <code>{row.original.actorId}</code>
      },
      {
        id: 'user',
        header: t('history-user'),
        cell: ({ row }) => <code>{row.original.userId}</code>
      },
      {
        id: 'before',
        header: t('history-before'),
        cell: ({ row }) =>
          row.original.previousRoles.length ? (
            <ul>
              {row.original.previousRoles.map((role) => (
                <li key={role.id}>
                  <RoleLabel role={role} />
                </li>
              ))}
            </ul>
          ) : (
            '—'
          )
      },
      {
        id: 'after',
        header: t('history-after'),
        cell: ({ row }) => <RoleLabel role={row.original.assignedRole} />
      }
    ],
    [t, formatter]
  );

  return (
    <section className='space-y-3'>
      <div className='flex flex-wrap items-center justify-between gap-3'>
        <h2 className='font-semibold'>{t('history-title')}</h2>
        <Button
          type='button'
          variant='outline'
          size='sm'
          onClick={() => {
            setCursors([null]);
            reload();
          }}
        >
          {t('history-refresh')}
        </Button>
      </div>
      {result.status === 'loading' && (
        <p role='status'>{t('history-loading')}</p>
      )}
      {result.status === 'error' && (
        <p role='alert' className='text-destructive'>
          {t('history-error')}
        </p>
      )}
      {page && (
        <DataTableShell
          ariaLabel={t('history-title')}
          emptyMessage={t('history-empty')}
          columns={columns}
          enableSorting={false}
          data={page.items}
          getRowId={(row) => row.cursor}
          pagination={
            <DataTableCursorPagination
              onPrevious={
                cursors.length > 1
                  ? () =>
                      setCursors((current) =>
                        current.length > 1 && current.at(-1) === after
                          ? current.slice(0, -1)
                          : current
                      )
                  : undefined
              }
              onNext={
                next && !cursors.includes(next)
                  ? () =>
                      setCursors((current) =>
                        current.at(-1) === after && !current.includes(next)
                          ? [...current, next]
                          : current
                      )
                  : undefined
              }
            />
          }
        />
      )}
    </section>
  );
}
