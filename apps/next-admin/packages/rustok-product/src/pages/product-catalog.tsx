'use client';

import { useCallback, useEffect } from 'react';
import { useRouter } from 'next/navigation';
import { Card, CardContent } from '@/shared/ui/shadcn/card';
import { useAdminQuery } from '@/shared/hooks/use-admin-query';
import { useDashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';
import {
  listProducts,
  listCatalogCategorySearchOptions,
  listCatalogAttributeSearchOptions,
  listAdminCatalogFacets,
  normalizeProductAdminPageForTotal,
  type ListProductsFilter
} from '..';
import { ProductTable } from '../components/products/product-table';

type CatalogFilter = Omit<ListProductsFilter, 'page' | 'perPage'> & {
  page: number;
  perPage: number;
};

export function ProductCatalog({
  filter,
  locale,
  routeQuery,
  currentQuery
}: {
  filter: CatalogFilter;
  locale: string;
  routeQuery: Record<string, string>;
  currentQuery: string;
}) {
  const { graphqlScope, loading } = useDashboardSessionScope();
  const router = useRouter();
  const { page, perPage, categoryId, attributeFilters, sortBy, sortDirection } =
    filter;
  const load = useCallback(async () => {
    if (!graphqlScope) throw new Error('Sign in again to manage products.');
    const result = await listProducts(graphqlScope, filter, locale);
    const normalizedPage = normalizeProductAdminPageForTotal(
      page,
      result.total,
      perPage
    );
    if (normalizedPage !== page) return { normalizedPage, result };

    const [categories, attributes] = await Promise.allSettled([
      listCatalogCategorySearchOptions(graphqlScope, locale),
      listCatalogAttributeSearchOptions(graphqlScope, locale)
    ]);
    const attributeOptions =
      attributes.status === 'fulfilled' ? attributes.value : [];
    const selectedCodes = new Set(
      (attributeFilters ?? [])
        .filter((entry) => entry.includes('='))
        .map((entry) => entry.slice(0, entry.indexOf('=')).toLowerCase())
    );
    // Keep active facet choices visible when the owner caps the number of counted facets.
    const codes = [
      ...attributeOptions.filter(({ value }) =>
        selectedCodes.has(value.toLowerCase())
      ),
      ...attributeOptions.filter(
        ({ value }) => !selectedCodes.has(value.toLowerCase())
      )
    ].map(({ value }) => value);
    const [facets] = await Promise.allSettled([
      listAdminCatalogFacets(graphqlScope, filter, codes, locale)
    ]);
    return { normalizedPage, result, categories, attributes, facets };
  }, [graphqlScope, filter, locale, page, perPage, attributeFilters]);
  const { result } = useAdminQuery(load);
  const normalizedPage =
    result.status === 'ready' ? result.data.normalizedPage : page;

  useEffect(() => {
    if (normalizedPage === page) return;
    const query = new URLSearchParams(currentQuery);
    query.set('page', String(normalizedPage));
    query.set('perPage', String(perPage));
    router.replace(`/dashboard/product?${query.toString()}`);
  }, [router, currentQuery, normalizedPage, page, perPage]);

  if (loading || result.status === 'loading' || normalizedPage !== page) {
    return <p role='status'>Loading products…</p>;
  }
  if (result.status === 'error') {
    return (
      <Card className='border-destructive/50'>
        <CardContent className='text-destructive py-6 text-sm' role='alert'>
          {graphqlScope
            ? 'Product catalog is temporarily unavailable.'
            : 'Sign in again to manage products.'}
        </CardContent>
      </Card>
    );
  }
  const { result: products, categories, attributes, facets } = result.data;
  const filtersUnavailable = [categories, attributes, facets].some(
    (state) => state?.status === 'rejected'
  );
  return (
    <>
      {filtersUnavailable && (
        <p role='alert'>Some catalog filters could not be loaded.</p>
      )}
      <ProductTable
        data={products.items}
        totalItems={products.total}
        categoryOptions={
          categories?.status === 'fulfilled' ? categories.value : []
        }
        attributeOptions={
          attributes?.status === 'fulfilled' ? attributes.value : []
        }
        facets={facets?.status === 'fulfilled' ? facets.value : []}
        categoryId={categoryId ?? undefined}
        attributeFilters={attributeFilters ?? []}
        sortBy={sortBy ?? undefined}
        sortDirection={sortDirection ?? undefined}
        perPage={perPage}
        routeQuery={routeQuery}
      />
    </>
  );
}
