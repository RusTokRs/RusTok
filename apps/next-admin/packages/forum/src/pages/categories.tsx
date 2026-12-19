'use client';

import { useCallback } from 'react';
import { useAdminQuery } from '@/shared/hooks/use-admin-query';
import { useDashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';
import { fetchAdminCategoryTree } from '../api/forum';
import { CategoryTreeAdmin } from '../components/category-tree-admin';

export function ForumCategories() {
  const { graphqlScope, scope, loading } = useDashboardSessionScope();
  const load = useCallback(async () => {
    if (!graphqlScope) throw new Error('Sign in to manage forum categories.');
    return fetchAdminCategoryTree(graphqlScope);
  }, [graphqlScope]);
  const { result } = useAdminQuery(load);
  if (loading || result.status === 'loading')
    return <p role='status'>Loading forum categories…</p>;
  if (result.status === 'error') return <p role='alert'>{result.message}</p>;
  if (!graphqlScope) return null;
  return (
    <CategoryTreeAdmin
      key={scope?.key}
      initialCategories={result.data}
      gqlOpts={graphqlScope}
    />
  );
}
