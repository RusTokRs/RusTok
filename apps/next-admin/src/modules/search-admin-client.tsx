'use client';

import { useCallback, useEffect, useMemo, useState } from 'react';
import {
  SearchAdminPage,
  type SearchAdminPageProps
} from '@rustok/search-admin';
import {
  listCatalogAttributeSearchOptions,
  listCatalogCategorySearchOptions
} from '@rustok/product-admin';
import {
  graphqlRequest,
  type AdminGraphqlExecutor
} from '@/shared/api/graphql';
import { useDashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';
import { useEnabledModulesContext } from '@/shared/lib/enabled-modules-context';

type SearchAdminClientProps = Pick<
  SearchAdminPageProps,
  'initialQuery' | 'initialTab'
> & {
  locale: string;
};

export function SearchAdminClient({
  locale,
  ...props
}: SearchAdminClientProps) {
  const { scope, loading } = useDashboardSessionScope();
  const { enabledModules } = useEnabledModulesContext();
  const catalogScope = enabledModules.includes('product') ? scope : null;
  const request = useMemo(
    () => (catalogScope ? { scope: catalogScope, locale } : null),
    [catalogScope, locale]
  );
  const [catalog, setCatalog] = useState<{
    request: NonNullable<typeof request>;
    categoryOptions?: Awaited<
      ReturnType<typeof listCatalogCategorySearchOptions>
    >;
    attributeOptions?: Awaited<
      ReturnType<typeof listCatalogAttributeSearchOptions>
    >;
    failed?: boolean;
  }>();

  const execute: AdminGraphqlExecutor = useCallback(
    (query, variables, _token, tenantSlug, options) =>
      graphqlRequest(query, variables, undefined, tenantSlug, {
        ...options,
        tenantId: scope?.tenantId,
        locale
      }),
    [scope?.tenantId, locale]
  );

  useEffect(() => {
    if (!request) return;
    let active = true;
    const { scope, locale } = request;
    const opts = {
      expectedSessionId: scope.sessionId,
      tenantSlug: scope.tenantSlug,
      tenantId: scope.tenantId
    };
    void Promise.all([
      listCatalogCategorySearchOptions(opts, locale),
      listCatalogAttributeSearchOptions(opts, locale)
    ]).then(
      ([categoryOptions, attributeOptions]) => {
        if (active) setCatalog({ request, categoryOptions, attributeOptions });
      },
      () => {
        if (active) setCatalog({ request, failed: true });
      }
    );
    return () => {
      active = false;
    };
  }, [request]);

  if (loading) return <p role='status'>Loading search…</p>;
  const options = catalog?.request === request ? catalog : undefined;
  return (
    <>
      {options?.failed && (
        <p role='alert'>Product search filters could not be loaded.</p>
      )}
      <SearchAdminPage
        key={scope?.key}
        {...props}
        graphql={execute}
        expectedSessionId={scope?.sessionId}
        tenantSlug={scope?.tenantSlug}
        categoryOptions={options?.categoryOptions}
        attributeOptions={options?.attributeOptions}
      />
    </>
  );
}
