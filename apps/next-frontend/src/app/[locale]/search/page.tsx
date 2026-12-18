/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

import type { Metadata } from 'next';
import { getTranslations } from '@rustok/next-fluent/server';
import { storefrontGraphql } from '@/shared/lib/graphql.server';
import { getStorefrontTenantSlug } from '@/shared/api/modules';
import { buildRequestSeoMetadata } from '@/shared/seo/request-site.server';
import { resolveSeoPageContextForRoute } from '@/shared/seo/runtime';
import { fetchCatalogSearchOptions } from '@rustok/product-frontend';
import { parseProductCatalogRoute, type SearchCatalogFilterOption } from '@rustok/search-frontend/src/api';
import { parseSearchSource, SEARCH_SOURCE_PARAM } from '@rustok/search-frontend/src/scope';
import { SearchRouteClient } from '@/features/search/components/search-route-client';

interface SearchPageProps {
  params: Promise<{ locale: string }>;
  searchParams: Promise<Record<string, string | string[] | undefined>>;
}

export async function generateMetadata({
  params,
  searchParams,
}: SearchPageProps): Promise<Metadata> {
  const { locale } = await params;
  const catalog = parseProductCatalogRoute(await searchParams);
  const t = await getTranslations('Search');
  const isRu = locale === 'ru';
  const path = '/search';
  const seoResolution = await resolveSeoPageContextForRoute({
    locale,
    route: path,
  });

  return buildRequestSeoMetadata({
    locale,
    title: catalog ? (isRu ? 'Поиск по каталогу | RusToK' : 'Catalog Search | RusToK') : `${t('siteTitle')} | RusToK`,
    description: catalog
      ? (isRu ? 'Мгновенный поиск товаров, категорий и предложений с фасетной фильтрацией'
        : 'Instant catalog search for products, categories, and offers with faceted filtering')
      : t('siteDescription'),
    path,
    context: seoResolution.context,
    noindex: true,
  });
}

export default async function SearchRoutePage({
  params,
  searchParams,
}: SearchPageProps) {
  const { locale } = await params;
  const query = await searchParams;
  const tenantSlug = getStorefrontTenantSlug();
  const catalog = parseProductCatalogRoute(query);
  const sourceModule = catalog ? undefined : parseSearchSource(query[SEARCH_SOURCE_PARAM]);
  const t = await getTranslations('Search');

  const initialQuery =
    typeof query.q === 'string'
      ? query.q
      : typeof query.search === 'string'
      ? query.search
      : '';

  let categoryOptions: SearchCatalogFilterOption[] = [];
  let attributeOptions: SearchCatalogFilterOption[] = [];

  if (!catalog && (sourceModule === undefined || sourceModule === 'product')) {
    try {
      const opts = await fetchCatalogSearchOptions(
        storefrontGraphql,
        locale,
        tenantSlug
      );
      categoryOptions = opts.categoryOptions || [];
      attributeOptions = opts.attributeOptions || [];
    } catch {
      categoryOptions = [];
      attributeOptions = [];
    }
  }

  return (
    <main className='min-h-screen bg-background'>
      <div className='mx-auto max-w-7xl px-4 sm:px-6 lg:px-8 py-10 space-y-8'>
        <div className='space-y-2 border-b border-border pb-6'>
          <h1 className='text-3xl font-bold tracking-tight text-foreground sm:text-4xl'>
            {catalog ? t('catalogTitle') : t('siteTitle')}
          </h1>
          <p className='text-sm text-muted-foreground max-w-2xl'>
            {catalog ? (locale === 'ru'
              ? 'Мгновенный поиск товаров, подсказки на лету, фасетная фильтрация и ранжирование.'
              : 'Instant search across inventory, typeahead suggestions, faceted filters, and ranking.')
              : t('siteDescription')}
          </p>
        </div>

        <SearchRouteClient
          tenantSlug={tenantSlug}
          locale={locale}
          initialQuery={initialQuery}
          catalog={catalog}
          sourceModule={sourceModule}
          categoryOptions={categoryOptions}
          attributeOptions={attributeOptions}
        />
      </div>
    </main>
  );
}
