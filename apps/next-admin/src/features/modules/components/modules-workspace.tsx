'use client';

import { useCallback } from 'react';
import { useTranslations } from '@rustok/next-fluent/client';
import { useAdminQuery } from '@/shared/hooks/use-admin-query';
import { useDashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';
import {
  getActiveBuild,
  getBuildHistory,
  getModuleDeployment,
  listInstalledModules,
  listMarketplaceRegistryFreshness,
  listMarketplaceModules,
  listModules,
  type ModuleDeployment,
  type ModuleDeploymentSurface
} from '@/shared/api/modules';
import { ModulesList } from '@/features/modules/components/modules-list';
import {
  moduleOrchestrationAvailability,
  moduleOrchestrationErrors,
  readModuleOrchestration,
  requireAcknowledgedModuleRevisions
} from './module-refresh';
import type { GqlOpts } from '@/shared/api/graphql';
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle
} from '@/shared/ui/shadcn/card';

async function loadModules(opts: GqlOpts) {
  const loadErrors: string[] = [];

  async function safeLoad<T>(
    label: string,
    loader: () => Promise<T>,
    fallback: T
  ): Promise<T> {
    try {
      return await loader();
    } catch (error) {
      loadErrors.push(
        `${label}: ${error instanceof Error ? error.message : 'request failed'}`
      );
      return fallback;
    }
  }

  const [
    orchestration,
    marketplaceModules,
    marketplaceRegistryFreshness,
    deployment
  ] = await Promise.all([
    readModuleOrchestration(
      () => getActiveBuild(opts),
      () => getBuildHistory(10, 0, opts),
      () => listModules(opts),
      () => listInstalledModules(opts)
    ),
    safeLoad(
      'marketplace modules',
      () =>
        listMarketplaceModules(
          undefined,
          undefined,
          undefined,
          undefined,
          undefined,
          undefined,
          opts
        ),
      []
    ),
    safeLoad(
      'marketplace registry freshness',
      () => listMarketplaceRegistryFreshness(opts),
      []
    ),
    getModuleDeployment(opts).catch(() => null)
  ]);

  const { build, history } = orchestration;
  let composition = orchestration.modules;
  if (composition.status === 'fulfilled') {
    try {
      requireAcknowledgedModuleRevisions(
        composition.value[0].modules,
        composition.value[1],
        new Map()
      );
    } catch (reason) {
      composition = { status: 'rejected', reason };
    }
  }
  const observation = { build, history, modules: composition };
  return {
    modules:
      composition.status === 'fulfilled' ? composition.value[0].modules : [],
    marketplaceModules,
    marketplaceRegistryFreshness,
    installedModules:
      composition.status === 'fulfilled' ? composition.value[1] : [],
    activeBuild: build.status === 'fulfilled' ? build.value : null,
    ...moduleOrchestrationAvailability(observation),
    buildHistory: history.status === 'fulfilled' ? history.value : [],
    deployment,
    loadErrors,
    orchestrationErrors: moduleOrchestrationErrors(observation)
  };
}

function ModuleDeploymentPanel({
  deployment
}: {
  deployment: ModuleDeployment | null;
}) {
  const t = useTranslations('modules');
  const mountedLabel = (value: boolean | null) =>
    t(
      value === null
        ? 'deployment.unknown'
        : value
          ? 'deployment.embedded'
          : 'deployment.not.embedded'
    );
  const surfaceLabel = (surface: ModuleDeploymentSurface) =>
    [
      surface.stack ?? t('deployment.unknown'),
      surface.publicOrigin ?? t('deployment.unknown'),
      ...(surface.configuredStandalone ? [t('deployment.standalone')] : [])
    ].join(' · ');

  return (
    <Card>
      <CardHeader>
        <CardTitle>{t('deployment.title')}</CardTitle>
        <CardDescription>{t('deployment.description')}</CardDescription>
      </CardHeader>
      <CardContent>
        {deployment ? (
          <dl className='space-y-2 text-sm'>
            <div>
              <dt className='font-medium'>{t('deployment.node')}</dt>
              <dd>
                <code>
                  {deployment.hostMode ?? t('deployment.unknown')} ·{' '}
                  {deployment.hostProfile ?? t('deployment.unknown')}
                </code>
              </dd>
            </div>
            <div>
              <dt className='font-medium'>{t('deployment.admin')}</dt>
              <dd>
                <p>{mountedLabel(deployment.embeddedAdmin)}</p>
                <p className='break-all'>
                  {t('deployment.configured')}: {surfaceLabel(deployment.admin)}
                </p>
              </dd>
            </div>
            <div>
              <dt className='font-medium'>{t('deployment.storefronts')}</dt>
              <dd>
                <p>{mountedLabel(deployment.embeddedStorefront)}</p>
                {deployment.storefronts.length > 0 ? (
                  <ul className='mt-1 space-y-1'>
                    {deployment.storefronts.map((surface) => (
                      <li key={surface.id} className='break-all'>
                        <strong>{surface.id}</strong>: {surfaceLabel(surface)}
                      </li>
                    ))}
                  </ul>
                ) : (
                  <p>{t('deployment.empty')}</p>
                )}
              </dd>
            </div>
            <div>
              <dt className='font-medium'>
                {t('deployment.configured.profile')}
              </dt>
              <dd>
                <code>{deployment.configuredProfile}</code>
              </dd>
            </div>
            <div>
              <dt className='font-medium'>{t('deployment.revision')}</dt>
              <dd>{deployment.compositionRevision}</dd>
            </div>
          </dl>
        ) : (
          <p className='text-muted-foreground text-sm'>
            {t('deployment.unavailable')}
          </p>
        )}
      </CardContent>
    </Card>
  );
}

export function ModulesWorkspace() {
  const { scope, graphqlScope, loading } = useDashboardSessionScope();
  const load = useCallback(async () => {
    if (!graphqlScope) throw new Error('Sign in to manage modules.');
    return loadModules(graphqlScope);
  }, [graphqlScope]);
  const { result } = useAdminQuery(load);
  if (loading || result.status === 'loading')
    return <p role='status'>Loading modules…</p>;
  if (result.status === 'error') return <p role='alert'>{result.message}</p>;
  if (!graphqlScope) return null;
  const { deployment, ...modules } = result.data;
  return (
    <div className='space-y-6' key={scope?.key}>
      <ModuleDeploymentPanel deployment={deployment} />
      <ModulesList
        adminSurface='next-admin'
        apiOpts={graphqlScope}
        {...modules}
      />
    </div>
  );
}
