/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

import type { Metadata } from "next";
import { Suspense } from "react";
import { RelatedProductsSection } from "@rustok/product-relations-frontend";
import { locales } from "@/i18n-config";
import { cookies } from "next/headers";
import { ADMIN_TOKEN_KEY } from "@rustok/ui-auth/browser";
import { readStorefrontLocaleMode } from "@/shared/locale/read-storefront-mode";
import { cleanStorefrontHref } from "@/shared/locale/public-path";
import { ProductRouteClient } from "@/features/product/components/product-route-client";
import { notFound } from "next/navigation";
import { storefrontGraphql } from "@/shared/lib/graphql.server";
import { getStorefrontTenantSlug } from "@/shared/api/modules";
import { buildRequestSeoMetadata } from "@/shared/seo/request-site.server";
import { resolveSeoPageContextForRoute } from "@/shared/seo/runtime";
import {
  SameBrandProductsSection,
  ProductBreadcrumbs,
  ProductCategoryMetadata,
  readVerifiedProductCategory,
  fetchStorefrontProduct,
  fetchStorefrontProductPricing,
  assertBuyerQuote,
  parseBuyerRoute,
  ProductBuyerError,
  storefrontProductPath,
  storefrontProductSubject,
  type BuyerErrorCode,
  type BuyerRoute,
  type StorefrontProductPricingDetail,
} from "@rustok/product-frontend";

interface ProductPageProps {
  params: Promise<{ locale: string; slug: string }>;
  searchParams?: Promise<Record<string, string | string[] | undefined>>;
}

function routeSubject(slug: string, productId: string | string[] | undefined) {
  try {
    return storefrontProductSubject(slug, productId);
  } catch {
    notFound();
  }
}

export async function generateMetadata({
  params,
  searchParams,
}: ProductPageProps): Promise<Metadata> {
  const { locale, slug } = await params;
  const query = searchParams ? await searchParams : {};
  const subject = routeSubject(slug, query.product_id);
  const tenantSlug = getStorefrontTenantSlug();
  const product = await fetchStorefrontProduct(storefrontGraphql, subject, locale, tenantSlug, {
    includePrimaryBrand: false,
  });
  if (!product) notFound();

  const translation =
    product.translations.find((t) => t.locale === locale) ||
    product.translations[0];

  const title = translation?.title || product.handle || "Product Details";
  const description =
    translation?.description?.slice(0, 160) ||
    "Buy product online at RusToK Storefront.";

  // Pinned buyer locations are navigation state, not owner-issued canonical SEO routes.
  if ("id" in subject) return { title, description, robots: { index: false } };

  const path = `/products/${slug}`;
  const seoResolution = await resolveSeoPageContextForRoute({ locale, route: path });
  return buildRequestSeoMetadata({
    locale,
    title: `${title} | RusToK`,
    description,
    path,
    context: seoResolution.context,
  });
}

export default async function ProductDetailPage({
  params,
  searchParams,
}: ProductPageProps) {
  const { locale, slug } = await params;
  const query = searchParams ? await searchParams : {};
  const subject = routeSubject(slug, query.product_id);
  const tenantSlug = getStorefrontTenantSlug();

  const product = await fetchStorefrontProduct(
    storefrontGraphql,
    subject,
    locale,
    tenantSlug,
  );

  if (!product) {
    notFound();
  }

  const primaryCategory = readVerifiedProductCategory(product.primaryCategoryId, locale, tenantSlug);
  const token = (await cookies()).get(ADMIN_TOKEN_KEY)?.value ?? null;
  const buyerPath = storefrontProductPath(locale, slug);
  const publicBuyerPath = (await readStorefrontLocaleMode()) === "shopper"
    ? cleanStorefrontHref(buyerPath, locale)
    : undefined;
  const originalSearch = new URLSearchParams();
  for (const [key, value] of Object.entries(query)) {
    if (Array.isArray(value))
      for (const entry of value) originalSearch.append(key, entry);
    else if (value !== undefined) originalSearch.set(key, value);
  }
  let buyerRoute: BuyerRoute | null = null;
  let buyerError: BuyerErrorCode | null = null;
  try {
    buyerRoute = parseBuyerRoute(product, query, locale);
  } catch (error) {
    buyerError = error instanceof ProductBuyerError ? error.code : "request";
  }

  let pricingData: StorefrontProductPricingDetail | null = null;
  if (buyerRoute?.selection.variant && buyerRoute.pricing.currencyCode) {
    const request = {
      ...buyerRoute.pricing,
      currencyCode: buyerRoute.pricing.currencyCode,
      quantity: buyerRoute.pricing.quantity ?? 1,
    };
    try {
      pricingData = await fetchStorefrontProductPricing(
        storefrontGraphql,
        product.id,
        locale,
        {
          currencyCode: request.currencyCode,
          regionId: request.regionId ?? undefined,
          priceListId: request.priceListId ?? undefined,
          channelId: request.channelId ?? undefined,
          channelSlug: request.channelSlug ?? undefined,
          quantity: request.quantity,
        },
        tenantSlug,
        token,
      );
      if (pricingData) assertBuyerQuote(product, pricingData, request);
    } catch {
      // Keep catalog content, but never seed the buyer panel with a rejected/partial quote.
      pricingData = null;
    }
  }

  return (
    <main className="min-h-screen bg-background">
      <div className="mx-auto max-w-7xl px-4 sm:px-6 lg:px-8 py-10">
        <ProductBreadcrumbs product={product} locale={locale} category={primaryCategory} />
        <ProductRouteClient
          key={JSON.stringify([tenantSlug, buyerPath, product.id, originalSearch.toString()])}
          product={product}
          locale={locale}
          tenantSlug={tenantSlug}
          path={buyerPath}
          publicPath={publicBuyerPath}
          localePaths={Object.fromEntries(
            locales.map((supported) => [
              supported,
              storefrontProductPath(
                supported,
                product.translations.find((item) => item.locale === supported)?.handle || slug,
              ),
            ]),
          )}
          initialSearch={originalSearch.toString()}
          initialRoute={buyerRoute}
          initialError={buyerError}
          initialQuote={pricingData}
          categoryMetadata={
            <Suspense fallback={null}>
              <ProductCategoryMetadata category={primaryCategory} locale={locale} />
            </Suspense>
          }
          recommendations={
            <div className="space-y-6">
              <Suspense fallback={null}>
                <RelatedProductsSection
                  productId={product.id}
                  locale={locale}
                  tenantSlug={tenantSlug}
                  routeCurrency={query.currency}
                />
              </Suspense>
              <Suspense fallback={null}>
                <SameBrandProductsSection
                  product={product}
                  locale={locale}
                  tenantSlug={tenantSlug}
                />
              </Suspense>
            </div>
          }
        />
      </div>
    </main>
  );
}
