/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 */

import type { Metadata } from 'next';
import Link from '@/shared/locale/shopper-navigation';
import { BrandLogo } from '@/features/brands/components/brand-logo';
import { notFound } from 'next/navigation';
import { getTranslations } from '@rustok/next-fluent/server';
import { storefrontGraphql } from '@/shared/lib/graphql.server';
import { getStorefrontTenantSlug } from '@/shared/api/modules';
import { ExternalLink } from 'lucide-react';
import {
  fetchStorefrontProducts,
  parseCatalogPage,
  ProductGrid,
  type StorefrontProductListResponse
} from '@rustok/product-frontend';

interface BrandDetailPageProps {
  params: Promise<{ locale: string; slug: string }>;
  searchParams: Promise<Record<string, string | string[] | undefined>>;
}

interface BrandDetail {
  id: string;
  slug: string;
  name: string;
  description?: string | null;
  websiteUrl?: string | null;
  logoImage?: { url: string } | null;
  isActive: boolean;
}

const BRAND_BY_SLUG_QUERY = `
query StorefrontBrandBySlug($slug: String!, $locale: String) {
  brandBySlug(slug: $slug, locale: $locale) {
    id
    slug
    name
    description
    websiteUrl
    logoImage { url }
    isActive
  }
}`;

async function loadBrand(locale: string, slug: string, tenantSlug?: string | null) {
  const response = await storefrontGraphql<{ brandBySlug: BrandDetail | null }>({
    query: BRAND_BY_SLUG_QUERY,
    variables: { slug, locale },
    tenant: tenantSlug ?? undefined
  });
  const brand = response.data?.brandBySlug;
  if (response.errors?.length || brand === undefined ||
      (brand !== null && typeof brand.isActive !== 'boolean')) {
    throw new Error('Brand could not be loaded');
  }
  return brand?.isActive ? brand : null;
}

export async function generateMetadata({
  params
}: Pick<BrandDetailPageProps, 'params'>): Promise<Metadata> {
  const { locale, slug } = await params;
  const brand = await loadBrand(locale, slug, await getStorefrontTenantSlug());
  if (!brand) notFound();
  return {
    title: `${brand.name} | RusToK`,
    description: brand.description || `Products by ${brand.name}`
  };
}

export default async function BrandDetailPage({
  params,
  searchParams
}: BrandDetailPageProps) {
  const [{ locale, slug }, query] = await Promise.all([params, searchParams]);
  const isRu = locale === 'ru';
  const tenantSlug = await getStorefrontTenantSlug();
  const brand = await loadBrand(locale, slug, tenantSlug);
  if (!brand) notFound();

  let productsResponse: StorefrontProductListResponse | null = null;
  try {
    productsResponse = await fetchStorefrontProducts(
      storefrontGraphql,
      locale,
      { page: parseCatalogPage(query.page), perPage: 24 },
      tenantSlug,
      brand.id
    );
  } catch {
    // Keep brand details visible; a failed read does not establish an empty catalog.
  }
  const catalogText = await getTranslations('Catalog');

  return (
    <div className='container mx-auto px-4 py-8 max-w-6xl'>
      {/* Breadcrumb */}
      <div className='flex items-center gap-2 text-xs text-muted-foreground mb-6'>
        <Link href={`/${locale}`} className='hover:underline'>
          {isRu ? 'Главная' : 'Home'}
        </Link>
        <span>/</span>
        <Link href={`/${locale}/brands`} className='hover:underline'>
          {isRu ? 'Бренды' : 'Brands'}
        </Link>
        <span>/</span>
        <span className='text-foreground'>{brand.name}</span>
      </div>

      {/* Brand Hero Header */}
      <div className='mb-10 rounded-2xl border border-border bg-card p-6 md:p-8 shadow-xs'>
        <div className='flex flex-col sm:flex-row items-start sm:items-center gap-6'>
          <BrandLogo name={brand.name} url={brand.logoImage?.url} large />

          <div className='flex-1'>
            <div className='flex flex-wrap items-center gap-3 mb-2'>
              <h1 className='text-2xl md:text-3xl font-bold tracking-tight text-foreground'>
                {brand.name}
              </h1>
              <span className='inline-flex items-center rounded-full bg-primary/10 px-2.5 py-0.5 text-xs font-medium text-primary'>
                {isRu ? 'Официальный бренд' : 'Official Brand'}
              </span>
            </div>

            {brand.description && (
              <p className='text-sm text-muted-foreground max-w-3xl mb-3'>
                {brand.description}
              </p>
            )}

            {brand.websiteUrl && (
              <a
                href={brand.websiteUrl}
                target='_blank'
                rel='noreferrer'
                className='inline-flex items-center gap-1.5 text-xs font-medium text-primary hover:underline'
              >
                {isRu ? 'Официальный сайт бренда' : 'Official Website'}
                <ExternalLink className='h-3.5 w-3.5' />
              </a>
            )}
          </div>
        </div>
      </div>

      {/* Brand Products Section */}
      <div className='space-y-6'>
        <div className='flex items-center justify-between border-b pb-4'>
          <h2 className='text-xl font-semibold tracking-tight text-foreground'>
            {isRu ? 'Товары бренда' : 'Brand Products'}
          </h2>
          {productsResponse && (
            <span className='text-xs text-muted-foreground font-mono'>
              {productsResponse.total} {isRu ? 'товаров' : 'products'}
            </span>
          )}
        </div>

        {!productsResponse ? (
          <p role='alert'>{catalogText('unavailable')}</p>
        ) : (
          <ProductGrid
            products={productsResponse.items}
            total={productsResponse.total}
            currentPage={productsResponse.page}
            perPage={productsResponse.perPage}
            hasNext={productsResponse.hasNext}
            locale={locale}
            showFilters={false}
            pagination={{ path: `/${encodeURIComponent(locale)}/brands/${encodeURIComponent(brand.slug)}`, query }}
          />
        )}
      </div>
    </div>
  );
}
