'use client';

import React from 'react';
import { useTranslations } from '@rustok/next-fluent/client';
import Link from '@/shared/locale/shopper-navigation';
import {
  fetchStorefrontProductCatalog, nextProductCatalogPage, productCatalogAxisTerms,
  productCatalogHref, toggleProductCatalogAxis,
  type ProductCatalogRoute, type ProductCatalogSearchPage, type SearchStorefrontPageProps,
} from './api';

export function ProductCatalogSearchView({ route, ...context }: SearchStorefrontPageProps & { route: ProductCatalogRoute }) {
  const t = useTranslations('Search');
  const [result, setResult] = React.useState<ProductCatalogSearchPage | 'unavailable'>();

  // Mount a fresh view per URL. On navigation a late response cannot populate the new route.
  const { graphql, token, tenantSlug, graphqlUrl, locale } = context;
  React.useEffect(() => {
    let active = true;
    if (route.query) {
      void fetchStorefrontProductCatalog(route, { graphql, token, tenantSlug, graphqlUrl, locale }).then(
        (page) => { if (active) setResult(page); },
        () => { if (active) setResult('unavailable'); },
      );
    }
    return () => { active = false; };
  }, [route, graphql, token, tenantSlug, graphqlUrl, locale]);

  const page = result && result !== 'unavailable' ? result : undefined;
  const next = page && nextProductCatalogPage(route.page, page.total);
  return (
    <section className="rounded-3xl border border-border bg-card p-6">
      <h2 className="text-2xl font-semibold">{t('catalogTitle')}</h2>
      <form method="get" className="mt-4 flex flex-wrap items-center gap-3">
        <input type="hidden" name="scope" value="catalog" />
        <input type="hidden" name="sku_facets" value={route.facetAxes.join(',')} />
        <input type="hidden" name="sku_axes" value={productCatalogAxisTerms(route)} />
        <label>
          {t('catalogQuery')}{' '}
          <input type="search" name="q" defaultValue={route.query} maxLength={256} />
        </label>
        <label>
          <input type="checkbox" name="in_stock" value="true" defaultChecked={route.inStockOnly} />{' '}
          {t('catalogInStock')}
        </label>
        <button type="submit">{t('catalogSubmit')}</button>
      </form>
      {route.query && result === undefined && <p role="status">{t('loading')}</p>}
      {result === 'unavailable' && (
        <div role="alert"><p>{t('unavailableTitle')}</p><p>{t('unavailableBody')}</p></div>
      )}
      {page && (
        <div className="mt-4 space-y-4">
          <output aria-label={t('catalogTotal')}>{page.total}</output>
          {page.items.length === 0 ? <p>{t('noResults')}</p> : (
            <ul>{page.items.map((item) => <li key={item.id}><Link href={item.url}>{item.title}</Link></li>)}</ul>
          )}
          {page.axisFacets.map((facet) => {
            const axis = facet.name.startsWith('axis:') ? facet.name.slice(5) : null;
            if (!axis) return null;
            return <ul key={facet.name} aria-label={t('catalogOptions')}>
              {facet.buckets.map((bucket) => (
                <li key={bucket.value}>
                  <a href={productCatalogHref(toggleProductCatalogAxis(route, axis, bucket.value))}>
                    {bucket.label ?? bucket.value} ({bucket.count})
                  </a>
                </li>
              ))}
            </ul>;
          })}
          <div className="flex gap-4">
            {route.page > 1 && <a href={productCatalogHref({ ...route, page: route.page - 1 })}>{t('catalogPrevious')}</a>}
            {next && <a href={productCatalogHref({ ...route, page: next })}>{t('catalogNext')}</a>}
          </div>
        </div>
      )}
    </section>
  );
}
