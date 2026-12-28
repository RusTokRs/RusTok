'use client';

import { useCallback, useState } from 'react';
import { usePathname, useRouter, useSearchParams } from 'next/navigation';
import { useTranslations } from '@rustok/next-fluent/client';
import { useAdminQuery } from '@/shared/hooks/use-admin-query';
import { useDashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';
import { Button } from '@/shared/ui/shadcn/button';
import {
  Card,
  CardContent,
  CardHeader,
  CardTitle
} from '@/shared/ui/shadcn/card';
import { DataTableCursorPagination } from '@/widgets/data-table/data-table-pagination';
import { getOverview } from '../api/backup';
import { BackupTable } from './backup-table';
import { RestoreReviewPanel } from './restore-review-panel';
import { ScheduleEditor } from './schedule-editor';
import { ManualCapturePanel } from './manual-capture-panel';

export function BackupPage() {
  const { scope, graphqlScope } = useDashboardSessionScope();
  const t = useTranslations('backup');
  if (!scope || !graphqlScope) return <p role='alert'>{t('forbidden')}</p>;
  // A replacement tenant session never inherits an earlier page or data.
  return <Catalog key={scope.key} scope={graphqlScope} />;
}

const ARCHIVE_QUERY_KEY = 'archive_sha256' as const;

function Catalog({ scope }: { scope: Parameters<typeof getOverview>[0] }) {
  const t = useTranslations('backup');
  const router = useRouter();
  const pathname = usePathname();
  const searchParams = useSearchParams();
  const selected = searchParams.get(ARCHIVE_QUERY_KEY);
  const setSelected = (digest: string | null) => {
    if (selected === digest) return;
    const query = new URLSearchParams(searchParams.toString());
    if (digest) query.set(ARCHIVE_QUERY_KEY, digest);
    else query.delete(ARCHIVE_QUERY_KEY);
    const next = query.toString();
    router.replace(next ? pathname + '?' + next : pathname, { scroll: false });
  };
  const refreshCatalog = () => {
    setSelected(null);
    reload();
  };
  const [history, setHistory] = useState<(string | null)[]>([null]);
  const after = history[history.length - 1] ?? null;
  const load = useCallback(() => getOverview(scope, after), [scope, after]);
  const { result, reload } = useAdminQuery(load, {
    retainResultOnReload: false
  });
  const overview = result.status === 'ready' ? result.data : null;
  return (
    <section className='space-y-4'>
      <header className='flex flex-wrap items-center justify-between gap-2'>
        <div>
          <h1 className='text-2xl font-bold'>{t('title')}</h1>
          <p className='text-muted-foreground text-sm'>{t('description')}</p>
        </div>
        <Button
          onClick={() => {
            setHistory([null]);
            refreshCatalog();
          }}
        >
          {t('refresh')}
        </Button>
      </header>
      {result.status === 'loading' && <p role='status'>{t('loading')}</p>}
      {result.status === 'error' && (
        <p role='alert' className='text-destructive'>
          {result.message === 'forbidden'
            ? t('forbidden')
            : result.message === 'invalid'
              ? t('invalid')
              : t('unavailable')}
        </p>
      )}
      {overview && (
        <>
          <Card>
            <CardHeader>
              <CardTitle>{t('schedule')}</CardTitle>
            </CardHeader>
            <CardContent>
              <dl className='grid grid-cols-[1fr_auto] gap-2 text-sm'>
                <dt>{t('status')}</dt>
                <dd>
                  {overview.schedule == null
                    ? t('unconfigured')
                    : overview.schedule.enabled
                      ? t('enabled')
                      : t('paused')}
                </dd>
                <dt>{t('interval')}</dt>
                <dd>{overview.schedule?.intervalHours ?? '—'}</dd>
                <dt>{t('due')}</dt>
                <dd>{overview.dueEpoch ?? '—'}</dd>
                <dt>{t('claim')}</dt>
                <dd className='break-all'>
                  {overview.outstanding
                    ? `${overview.outstanding.claimId} (${overview.outstanding.dueEpoch})`
                    : '—'}
                </dd>
              </dl>
            </CardContent>
          </Card>
          <p className='text-muted-foreground text-sm'>{t('review-open')}</p>
          <BackupTable records={overview.records} onReview={setSelected} />
          <DataTableCursorPagination
            onPrevious={
              history.length > 1
                ? () => {
                    setSelected(null);
                    setHistory(history.slice(0, -1));
                  }
                : undefined
            }
            onNext={
              overview.nextAfter
                ? () => {
                    setSelected(null);
                    setHistory([...history, overview.nextAfter]);
                  }
                : undefined
            }
          />
          {selected && (
            <RestoreReviewPanel
              key={selected}
              scope={scope}
              digest={selected}
              onClose={() => setSelected(null)}
            />
          )}
        </>
      )}
      <ManualCapturePanel
        scope={scope}
        onPublished={() => {
          setHistory([null]);
          refreshCatalog();
        }}
      />
      <ScheduleEditor scope={scope} onChanged={refreshCatalog} />
    </section>
  );
}
