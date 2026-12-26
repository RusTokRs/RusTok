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
import { getCacheDeploymentStatus, getCacheHealth } from '../api/cache';

export function CacheAdminPage() {
  const t = useTranslations('cache');
  const { graphqlScope: opts } = useDashboardSessionScope();
  const loadDeployment = useCallback(async () => {
    if (!opts) throw new Error('Sign in to continue.');
    return getCacheDeploymentStatus(opts);
  }, [opts]);
  const loadHealth = useCallback(async () => {
    if (!opts) throw new Error('Sign in to continue.');
    return getCacheHealth(opts);
  }, [opts]);
  const { result: deployment } = useAdminQuery(loadDeployment);
  const { result: health } = useAdminQuery(loadHealth);
  if (!opts) return null;

  const backendLabels = {
    memory: t('deployment.memory'),
    redis: t('deployment.redis')
  };
  const sourceLabels = {
    configuration: t('deployment.configuration'),
    environment: t('deployment.environment'),
    default: t('deployment.default')
  };

  return (
    <div className='grid gap-4 md:grid-cols-2'>
      <Card>
        <CardHeader>
          <CardTitle>{t('deployment.title')}</CardTitle>
        </CardHeader>
        <CardContent>
          {deployment.status === 'loading' && (
            <p role='status'>{t('loading')}</p>
          )}
          {deployment.status === 'error' && (
            <p role='alert' className='text-destructive'>
              {t('deployment.unavailable')}
            </p>
          )}
          {deployment.status === 'ready' && (
            <dl className='grid grid-cols-[1fr_auto] gap-x-4 gap-y-2 text-sm'>
              <dt>{t('deployment.backend')}</dt>
              <dd>{backendLabels[deployment.data.backend]}</dd>
              <dt>{t('deployment.source')}</dt>
              <dd>{sourceLabels[deployment.data.source]}</dd>
              <dt>{t('deployment.restart')}</dt>
              <dd>{deployment.data.restartRequired ? t('yes') : t('no')}</dd>
            </dl>
          )}
        </CardContent>
      </Card>
      <Card>
        <CardHeader>
          <CardTitle>{t('health.title')}</CardTitle>
          <CardDescription>{t('health.description')}</CardDescription>
        </CardHeader>
        <CardContent className='space-y-2'>
          {health.status === 'loading' && <p role='status'>{t('loading')}</p>}
          {health.status === 'error' && (
            <p role='alert' className='text-destructive'>
              {t('health.unavailable')}
            </p>
          )}
          {health.status === 'ready' && (
            <div className='space-y-3 text-sm'>
              <div className='flex items-center justify-between'>
                <span className='text-muted-foreground'>
                  {t('health.backend')}
                </span>
                <span className='font-mono font-medium'>
                  {health.data.backend}
                </span>
              </div>
              <div className='flex items-center justify-between'>
                <span className='text-muted-foreground'>
                  {t('health.configured')}
                </span>
                {health.data.redisConfigured ? (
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
                {health.data.redisHealthy ? (
                  <Badge
                    variant='outline'
                    className='border-emerald-500/30 bg-emerald-500/10 text-emerald-600'
                  >
                    {t('yes')}
                  </Badge>
                ) : health.data.redisConfigured ? (
                  <Badge variant='destructive'>{t('no')}</Badge>
                ) : (
                  <span className='text-muted-foreground'>—</span>
                )}
              </div>
              {health.data.redisError && (
                <div className='pt-2'>
                  <p className='text-muted-foreground text-xs'>
                    {t('health.error')}:
                  </p>
                  <p className='text-destructive text-xs break-all'>
                    {health.data.redisError}
                  </p>
                </div>
              )}
            </div>
          )}
        </CardContent>
      </Card>
    </div>
  );
}

export const CachePage = CacheAdminPage;
