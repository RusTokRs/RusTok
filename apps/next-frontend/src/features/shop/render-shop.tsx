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
import { notFound, redirect } from "next/navigation";
import { forLocale } from "@rustok/next-fluent/server";
import { PublishedSectionHome } from "@rustok/pages-frontend";
import {
  ShopCatalog, ShopCatalogCategories, ShopCatalogNewProducts, ShopLanding, ShopOverviewUnavailable,
} from "@rustok/product-frontend";
import { getStorefrontTenantSlug } from "@/shared/api/modules";
import { buildRequestSeoMetadata } from "@/shared/seo/request-site.server";
import { localizedPath } from "@/shared/seo/site";
import { resolveSeoPageContextForRoute } from "@/shared/seo/runtime";
import { readStorefrontLocaleMode } from "@/shared/locale/read-storefront-mode";
import { cleanStorefrontHref, storefrontLanguageHref } from "@/shared/locale/public-path";
import { DEFAULT_SHOP_SEGMENT, resolveShopRoute, shopHref } from "./routes";

export async function buildShopMetadata(locale: string, segment: string): Promise<Metadata> {
  const route = await resolveShopRoute(getStorefrontTenantSlug(), locale, segment);
  if (!route) notFound();
  const [t, seo] = await Promise.all([
    forLocale(locale, "Catalog"),
    resolveSeoPageContextForRoute({ locale, route: "/" + DEFAULT_SHOP_SEGMENT }),
  ]);
  const metadata = await buildRequestSeoMetadata({
    locale,
    path: "/" + route.canonical,
    title: t("shopTitle"),
    description: t("subtitle"),
    context: seo.context,
  });
  return {
    ...metadata,
    alternates: {
      ...metadata.alternates,
      canonical: route.href,
      languages: Object.fromEntries(
        Array.from(route.routes, ([language, path]) => [language, shopHref(language, path)]),
      ),
    },
    ...(metadata.openGraph && { openGraph: { ...metadata.openGraph, url: route.href } }),
  };
}

export async function renderShop(locale: string, segment: string) {
  const tenantSlug = getStorefrontTenantSlug();
  const [route, localeMode] = await Promise.all([
    resolveShopRoute(tenantSlug, locale, segment),
    readStorefrontLocaleMode(),
  ]);
  if (!route) notFound();
  const publicHref = localeMode === "shopper" ? cleanStorefrontHref(route.href, locale) : route.href;
  if (segment !== route.canonical) redirect(publicHref);
  const catalog = { locale, tenantSlug, retryHref: publicHref };
  // Native GET forms cannot use the shopper Link adapter to rewrite their action.
  const explicitCatalogHref = localizedPath(locale, "/products");
  const catalogHref = localeMode === "shopper"
    ? cleanStorefrontHref(explicitCatalogHref, locale)
    : explicitCatalogHref;

  return (
    <main className="rustok-page-wrapper min-h-screen bg-background">
      <ShopLanding
        locale={locale}
        catalogHref={catalogHref}
        languages={Array.from(route.routes, ([language, path]) => ({
          locale: language,
          href: localeMode
            ? storefrontLanguageHref(shopHref(language, path))
            : shopHref(language, path),
        }))}
        explicitLanguageNavigation={localeMode !== null}
        decoration={
          <Suspense fallback={null}>
            <PublishedSectionHome
              section="SHOP"
              locale={locale}
              tenantSlug={tenantSlug}
              fallback={<ShopCatalog {...catalog} />}
              shopCatalog={{
                categories: <ShopCatalogCategories {...catalog} />,
                newProducts: ({ count, categoryId }) => <ShopCatalogNewProducts {...catalog} count={count} categoryId={categoryId} />,
              }}
              unavailable={<ShopOverviewUnavailable locale={locale} retryHref={publicHref} />}
            />
          </Suspense>
        }
      />
    </main>
  );
}
