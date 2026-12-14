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
import { forLocale } from "@rustok/next-fluent/server";
import { PublishedSectionHome } from "@rustok/pages-frontend";
import { ShopLanding } from "@rustok/product-frontend";
import { getStorefrontTenantSlug } from "@/shared/api/modules";
import { buildSeoMetadata } from "@/shared/seo/metadata";
import { resolveSeoPageContextForRoute } from "@/shared/seo/runtime";

type ShopPageProps = { params: Promise<{ locale: string }> };
const SHOP_ROUTE = "/shop";

export async function generateMetadata({ params }: ShopPageProps): Promise<Metadata> {
  const { locale } = await params;
  const t = await forLocale(locale, "Catalog");
  const seo = await resolveSeoPageContextForRoute({ locale, route: SHOP_ROUTE });
  return buildSeoMetadata({
    locale,
    path: SHOP_ROUTE,
    title: t("shopTitle"),
    description: t("subtitle"),
    context: seo.context,
  });
}

export default async function ShopPage({ params }: ShopPageProps) {
  const { locale } = await params;
  return (
    <main className="rustok-page-wrapper min-h-screen bg-background">
      <ShopLanding
        locale={locale}
        decoration={
          <Suspense fallback={null}>
            <PublishedSectionHome
              section="SHOP"
              locale={locale}
              tenantSlug={getStorefrontTenantSlug()}
            />
          </Suspense>
        }
      />
    </main>
  );
}
