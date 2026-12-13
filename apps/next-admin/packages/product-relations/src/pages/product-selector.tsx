'use client';

import { useCallback } from 'react';
import Link from 'next/link';
import { useLocale } from '@rustok/next-fluent/client';
import { listProducts } from '@rustok/product-admin';
import { useAdminQuery } from '@/shared/hooks/use-admin-query';
import { useDashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';

export function ProductSelector({ query }: { query: string }) {
  const { graphqlScope, loading } = useDashboardSessionScope();
  const locale = useLocale();
  const load = useCallback(async () => {
    if (!graphqlScope) throw new Error('Sign in to manage product relations.');
    return (
      await listProducts(graphqlScope, { search: query, perPage: 20 }, locale)
    ).items;
  }, [graphqlScope, locale, query]);
  const { result } = useAdminQuery(load);

  return (
    <section className='space-y-4 rounded-lg border p-4'>
      <h2 className='font-semibold'>Select a product</h2>
      <form
        method='get'
        action='/dashboard/product-relations'
        className='flex gap-2'
      >
        <label className='sr-only' htmlFor='relations-product-search'>
          Find products
        </label>
        <input
          id='relations-product-search'
          name='q'
          defaultValue={query}
          className='bg-background rounded-md border px-3 py-2'
        />
        <button type='submit' className='rounded-md border px-3 py-2'>
          Search
        </button>
      </form>
      {loading || result.status === 'loading' ? (
        <p role='status'>Loading products…</p>
      ) : result.status === 'error' ? (
        <p role='alert'>{result.message}</p>
      ) : result.data.length === 0 ? (
        <p>No products found.</p>
      ) : (
        <ul className='space-y-2'>
          {result.data.map(({ id, title }) => (
            <li key={id}>
              <Link
                href={`/dashboard/product-relations?productId=${encodeURIComponent(id)}`}
                className='underline'
              >
                {title}
              </Link>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}
