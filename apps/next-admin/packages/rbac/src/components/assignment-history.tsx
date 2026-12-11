'use client';

import { useCallback, useMemo, useState } from 'react';
import type { ColumnDef, StockFeatures } from '@tanstack/react-table';
import { useFormatter, useTranslations } from '@rustok/next-fluent/client';
import { useAdminQuery } from '@/shared/hooks/use-admin-query';
import { Button } from '@/shared/ui/shadcn/button';
import { Input } from '@/shared/ui/shadcn/input';
import { Label } from '@/shared/ui/shadcn/label';
import { DataTableShell } from '@/widgets/data-table/data-table-shell';
import { DataTableCursorPagination } from '@/widgets/data-table/data-table-pagination';
import {
  EMPTY_HISTORY_FILTERS,
  loadRoleAssignmentHistory,
  parseHistoryFilters,
  type AssignmentHistoryEntry,
  type HistoryFilters,
  type HistoryRole
} from '../api/assignment-history';

function RoleLabel({ role }: { role: HistoryRole }) {
  return <code title={role.id}>{role.slug}</code>;
}

export function AssignmentHistory({
  tenantId,
  tenantSlug,
  expectedSessionId,
  initialUserId = null
}: {
  tenantId: string;
  tenantSlug: string;
  expectedSessionId: string;
  initialUserId?: string | null;
}) {
  const t = useTranslations('rbac');
  const formatter = useFormatter();
  const [{ filters, cursors }, setNavigation] = useState<{
    filters: HistoryFilters;
    cursors: (string | null)[];
  }>({
    filters: { ...EMPTY_HISTORY_FILTERS, userId: initialUserId },
    cursors: [null]
  });
  const [userDraft, setUserDraft] = useState(initialUserId ?? '');
  const [actorDraft, setActorDraft] = useState('');
  const [fromDraft, setFromDraft] = useState('');
  const [throughDraft, setThroughDraft] = useState('');
  const [filterError, setFilterError] = useState<
    'user' | 'actor' | 'dates' | null
  >(null);
  const filtered = !!(
    filters.userId ||
    filters.actorId ||
    filters.occurredFrom ||
    filters.occurredThrough
  );
  const after = cursors.at(-1) ?? null;
  const load = useCallback(
    () =>
      loadRoleAssignmentHistory(
        { tenantId, tenantSlug, expectedSessionId },
        filters,
        after
      ),
    [tenantId, tenantSlug, expectedSessionId, filters, after]
  );
  const { result, reload } = useAdminQuery(load, {
    retainResultOnReload: false
  });
  const page = result.status === 'ready' ? result.data : null;
  const next = page?.nextAfter;

  function applyFilters(clear = false) {
    const parsed = clear
      ? { filters: EMPTY_HISTORY_FILTERS }
      : parseHistoryFilters(userDraft, actorDraft, fromDraft, throughDraft);
    if ('error' in parsed) {
      setFilterError(parsed.error);
      return;
    }
    const nextFilters = parsed.filters;
    setFilterError(null);
    setUserDraft(nextFilters.userId ?? '');
    setActorDraft(nextFilters.actorId ?? '');
    setFromDraft(nextFilters.occurredFrom ?? '');
    setThroughDraft(nextFilters.occurredThrough ?? '');
    setNavigation((current) =>
      current.filters.userId === nextFilters.userId &&
      current.filters.actorId === nextFilters.actorId &&
      current.filters.occurredFrom === nextFilters.occurredFrom &&
      current.filters.occurredThrough === nextFilters.occurredThrough
        ? current
        : { filters: nextFilters, cursors: [null] }
    );
  }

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
            setNavigation((current) => ({ ...current, cursors: [null] }));
            reload();
          }}
        >
          {t('history-refresh')}
        </Button>
      </div>
      <form
        className='flex flex-wrap items-end gap-3'
        onSubmit={(event) => {
          event.preventDefault();
          applyFilters();
        }}
      >
        <div className='space-y-1'>
          <Label htmlFor='rbac-history-user-filter'>
            {t('history-filterUser')}
          </Label>
          <Input
            id='rbac-history-user-filter'
            className='w-80 max-w-full'
            maxLength={64}
            autoComplete='off'
            value={userDraft}
            onChange={(event) => setUserDraft(event.target.value)}
            aria-invalid={filterError === 'user'}
          />
        </div>
        <div className='space-y-1'>
          <Label htmlFor='rbac-history-actor-filter'>
            {t('history-filterActor')}
          </Label>
          <Input
            id='rbac-history-actor-filter'
            className='w-80 max-w-full'
            maxLength={64}
            autoComplete='off'
            value={actorDraft}
            onChange={(event) => setActorDraft(event.target.value)}
            aria-invalid={filterError === 'actor'}
          />
        </div>
        <div className='space-y-1'>
          <Label htmlFor='rbac-history-from'>{t('history-occurredFrom')}</Label>
          <Input
            id='rbac-history-from'
            type='date'
            className='w-40'
            min='0001-01-01'
            max='9999-12-31'
            value={fromDraft}
            onChange={(event) => setFromDraft(event.target.value)}
            aria-invalid={filterError === 'dates'}
          />
        </div>
        <div className='space-y-1'>
          <Label htmlFor='rbac-history-through'>
            {t('history-occurredThrough')}
          </Label>
          <Input
            id='rbac-history-through'
            type='date'
            className='w-40'
            min='0001-01-01'
            max='9999-12-31'
            value={throughDraft}
            onChange={(event) => setThroughDraft(event.target.value)}
            aria-invalid={filterError === 'dates'}
          />
        </div>
        <Button type='submit' variant='outline'>
          {t('history-applyFilters')}
        </Button>
        <Button
          type='button'
          variant='ghost'
          onClick={() => applyFilters(true)}
          disabled={
            !userDraft &&
            !actorDraft &&
            !fromDraft &&
            !throughDraft &&
            !filtered &&
            !filterError
          }
        >
          {t('history-clearFilters')}
        </Button>
      </form>
      {filterError && (
        <p role='alert' className='text-destructive'>
          {t(
            filterError === 'user'
              ? 'history-invalidUser'
              : filterError === 'actor'
                ? 'history-invalidActor'
                : 'history-invalidDates'
          )}
        </p>
      )}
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
          emptyMessage={t(filtered ? 'history-noMatches' : 'history-empty')}
          columns={columns}
          enableSorting={false}
          data={page.items}
          getRowId={(row) => row.cursor}
          pagination={
            <DataTableCursorPagination
              onPrevious={
                cursors.length > 1
                  ? () =>
                      setNavigation((current) =>
                        current.filters === filters &&
                        current.cursors.length > 1 &&
                        current.cursors.at(-1) === after
                          ? {
                              ...current,
                              cursors: current.cursors.slice(0, -1)
                            }
                          : current
                      )
                  : undefined
              }
              onNext={
                next && !cursors.includes(next)
                  ? () =>
                      setNavigation((current) =>
                        current.filters === filters &&
                        current.cursors.at(-1) === after &&
                        !current.cursors.includes(next)
                          ? { ...current, cursors: [...current.cursors, next] }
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
