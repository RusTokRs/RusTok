'use client';

import { useCallback } from 'react';
import { useAdminQuery } from '@/shared/hooks/use-admin-query';
import { useDashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';
import {
  getActiveBuild,
  getBuildHistory,
  listInstalledModules,
  listMarketplaceRegistryFreshness,
  listMarketplaceModules,
  listModules
} from '@/shared/api/modules';
import { ModulesList } from '@/features/modules/components/modules-list';
import type { GqlOpts } from '@/shared/api/graphql';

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
    modulesData,
    marketplaceModules,
    marketplaceRegistryFreshness,
    installedModules,
    activeBuild,
    buildHistory
  ] = await Promise.all([
    safeLoad('module registry', () => listModules(opts), { modules: [] }),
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
    safeLoad('installed modules', () => listInstalledModules(opts), []),
    safeLoad('active build', () => getActiveBuild(opts), null),
    safeLoad('build history', () => getBuildHistory(10, 0, opts), [])
  ]);

  return {
    modules: modulesData.modules,
    marketplaceModules,
    marketplaceRegistryFreshness,
    installedModules,
    activeBuild,
    buildHistory,
    loadErrors
  };
}

export function ModulesWorkspace() {
  const { scope, graphqlScope, loading } = useDashboardSessionScope();
  const load = useCallback(async () => {
    if (!graphqlScope) throw new Error('Sign in to manage modules.');
    return loadModules(graphqlScope);
  }, [graphqlScope]);
  const { result } = useAdminQuery(load);
  if (loading || result.status === 'loading') return <p role='status'>Loading modules…</p>;
  if (result.status === 'error') return <p role='alert'>{result.message}</p>;
  if (!graphqlScope) return null;
  return <ModulesList key={scope?.key} adminSurface='next-admin' apiOpts={graphqlScope} {...result.data} />;
}
