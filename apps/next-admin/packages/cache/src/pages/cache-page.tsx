'use client';

import { useCallback } from 'react';
import { useAdminQuery } from '@/shared/hooks/use-admin-query';
import { useDashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';
import { useTranslations } from '@rustok/next-fluent/client';
import { Badge } from '@/shared/ui/shadcn/badge';
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle
} from '@/shared/ui/shadcn/card';
import {
  getCacheHealth,
  getCacheSettings
} from '../api/cache';
import { CacheSettingsForm } from '../components/cache-settings-form';

export function CacheAdminPage() {
  const t = useTranslations('cache');
  const { graphqlScope: opts } = useDashboardSessionScope();
  const load = useCallback(async () => {
    if (!opts) throw new Error('Sign in to continue.');
    return Promise.all([getCacheHealth(opts), getCacheSettings(opts)]);
  }, [opts]);
  const { result } = useAdminQuery(load);
  if (result.status === 'loading') return <p role='status'>Loading cache status…</p>;
  if (result.status === 'error') return <p role='alert'>{result.message}</p>;
  if (!opts) return null;
  const [health, settings] = result.data;

  return (
    <div className='space-y-6'>
      <div className='grid gap-4 md:grid-cols-2'>
        <Card>
          <CardHeader>
            <CardTitle>{t('health.title')}</CardTitle>
            <CardDescription>{t('health.description')}</CardDescription>
          </CardHeader>
          <CardContent className='space-y-2'>
            {health ? (
              <div className='space-y-3 text-sm'>
                <div className='flex items-center justify-between'>
                  <span className='text-muted-foreground'>
                    {t('health.backend')}
                  </span>
                  <span className='font-mono font-medium'>
                    {health.backend}
                  </span>
                </div>
                <div className='flex items-center justify-between'>
                  <span className='text-muted-foreground'>
                    {t('health.configured')}
                  </span>
                  {health.redisConfigured ? (
                    <Badge
                      variant='outline'
                      className='border-emerald-500/30 bg-emerald-500/10 text-emerald-600'
                    >
                      {t('yes')}
                    </Badge>
                  ) : (
                    <Badge variant='secondary'>{t('no')}</Badge>
                  )}
                </div>
                <div className='flex items-center justify-between'>
                  <span className='text-muted-foreground'>
                    {t('health.status')}
                  </span>
                  {health.redisHealthy ? (
                    <Badge
                      variant='outline'
                      className='border-emerald-500/30 bg-emerald-500/10 text-emerald-600'
                    >
                      {t('yes')}
                    </Badge>
                  ) : health.redisConfigured ? (
                    <Badge variant='destructive'>{t('no')}</Badge>
                  ) : (
                    <span className='text-muted-foreground'>—</span>
                  )}
                </div>
                {health.redisError && (
                  <div className='pt-2'>
                    <p className='text-muted-foreground text-xs'>
                      {t('health.error')}:
                    </p>
                    <p className='text-destructive text-xs break-all'>
                      {health.redisError}
                    </p>
                  </div>
                )}
              </div>
            ) : null}
          </CardContent>
        </Card>
      </div>

      {settings && (
        <CacheSettingsForm
          initialSettings={settings.settings}
          initialSchemaVersion={settings.schemaVersion}
          opts={opts}
        />
      )}
    </div>
  );
}

export const CachePage = CacheAdminPage;
