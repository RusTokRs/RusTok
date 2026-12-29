'use client';

import { useCallback } from 'react';
import { useTranslations } from '@rustok/next-fluent/client';
import { useAdminQuery } from '@/shared/hooks/use-admin-query';
import { Button } from '@/shared/ui/shadcn/button';
import {
  Card,
  CardContent,
  CardHeader,
  CardTitle
} from '@/shared/ui/shadcn/card';
import {
  DataTableStatic,
  type DataTableStaticColumn
} from '@/widgets/data-table/data-table-static';
import { getRestoreReview, type RestoreModuleReview } from '../api/backup';

export function RestoreReviewPanel({
  scope,
  digest,
  onClose
}: {
  scope: Parameters<typeof getRestoreReview>[0];
  digest: string;
  onClose: () => void;
}) {
  const t = useTranslations('backup');
  const load = useCallback(
    () => getRestoreReview(scope, digest),
    [scope, digest]
  );
  const { result } = useAdminQuery(load, { retainResultOnReload: false });
  const columns: DataTableStaticColumn<RestoreModuleReview>[] = [
    { id: 'slug', header: t('review-module'), cell: (row) => row.slug },
    {
      id: 'membership',
      header: t('review-membership'),
      cell: (row) =>
        row.sourceAlwaysOn === null
          ? t('review-extra')
          : row.targetAlwaysOn === null
            ? row.sourceAlwaysOn
              ? t('review-missing-required')
              : t('review-missing-optional')
            : t('review-present')
    },
    {
      id: 'declared',
      header: t('review-declared'),
      cell: (row) => row.sourceDeclaredVersion ?? '—'
    },
    {
      id: 'source',
      header: t('review-source'),
      cell: (row) => row.sourceRegistryVersion ?? '—'
    },
    {
      id: 'target',
      header: t('review-target'),
      cell: (row) => row.targetRegistryVersion ?? '—'
    },
    {
      id: 'relation',
      header: t('review-relation'),
      cell: (row) => {
        switch (row.versionRelation) {
          case 'NOT_COMPARABLE':
            return t('review-not-comparable');
          case 'UNKNOWN_SOURCE':
            return t('review-unknown');
          case 'EQUAL':
            return t('review-equal');
          case 'DIFFERENT':
            return t('review-different');
        }
      }
    }
  ];
  return (
    <Card>
      <CardHeader>
        <CardTitle>{t('review-title')}</CardTitle>
        <Button onClick={onClose}>{t('review-close')}</Button>
      </CardHeader>
      <CardContent className='space-y-2'>
        <p className='font-mono break-all'>{digest}</p>
        <p>{t('review-note')}</p>
        {result.status === 'loading' && (
          <p role='status'>{t('review-loading')}</p>
        )}
        {result.status === 'error' && (
          <p role='alert' className='text-destructive'>
            {result.message === 'forbidden'
              ? t('forbidden')
              : result.message === 'invalid'
                ? t('review-invalid')
                : result.message === 'not-found'
                  ? t('review-not-found')
                  : result.message === 'passport-required'
                    ? t('review-passport')
                    : t('unavailable')}
          </p>
        )}
        {result.status === 'ready' && (
          <>
            <p role='status'>
              {result.data.membershipComplete
                ? t('review-complete')
                : t('review-incomplete')}
            </p>
            <p>
              {t('review-migrations')} {result.data.migrationCount}
            </p>
            <DataTableStatic
              rows={result.data.modules}
              columns={columns}
              getRowKey={(row) => row.slug}
              ariaLabel={t('review-title')}
              emptyState={t('empty')}
            />
          </>
        )}
      </CardContent>
    </Card>
  );
}
