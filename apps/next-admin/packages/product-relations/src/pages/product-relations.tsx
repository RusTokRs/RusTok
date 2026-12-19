'use client';

import { useCallback } from 'react';
import { useAdminQuery } from '@/shared/hooks/use-admin-query';
import { useDashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';
import { useLocale } from '@rustok/next-fluent/client';
import {
  addProductRelation,
  fetchProductRelations,
  removeProductRelation,
  reorderProductRelations
} from '../api/relations';
import { listProducts } from '@rustok/product-admin';
import { ProductRelationsCard } from '../components/products/product-relations-card';

export function ProductRelations({ productId }: { productId: string }) {
  const { scope, graphqlScope, loading } = useDashboardSessionScope();
  const locale = useLocale();
  const load = useCallback(async () => {
    if (!graphqlScope) throw new Error('Sign in to manage product relations.');
    return fetchProductRelations(graphqlScope, productId);
  }, [graphqlScope, productId]);
  const { result, reload } = useAdminQuery(load);
  if (loading || result.status === 'loading')
    return <p role='status'>Loading product relations…</p>;
  if (result.status === 'error') return <p role='alert'>{result.message}</p>;
  if (!graphqlScope) return null;
  return (
    <ProductRelationsCard
      key={JSON.stringify([scope?.key, productId])}
      productId={productId}
      relations={result.data}
      onSearchProducts={async (search) =>
        (await listProducts(graphqlScope, { search, perPage: 20 }, locale))
          .items
      }
      onAddRelation={async (input, idempotencyKey) => {
        await addProductRelation(graphqlScope, input, idempotencyKey);
        reload();
      }}
      onRemoveRelation={async (id) => {
        await removeProductRelation(graphqlScope, id);
        reload();
      }}
      onReorderRelations={async (id, type, orderedIds) => {
        await reorderProductRelations(graphqlScope, id, type, orderedIds);
        reload();
      }}
    />
  );
}
