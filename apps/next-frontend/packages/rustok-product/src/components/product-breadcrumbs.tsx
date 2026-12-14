/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

import { Suspense } from "react";
import Link from "@/shared/locale/shopper-navigation";
import { ChevronRight } from "lucide-react";
import { forLocale } from "@rustok/next-fluent/server";
import { parsePricingUuid } from "@rustok/pricing-frontend/core";
import { storefrontGraphql } from "@/shared/lib/graphql.server";
import { localizedPath } from "@/shared/seo/site";
import { fetchCatalogSearchOptions } from "../api/products";
import type { StorefrontProductDetail } from "../api/types";
import { storefrontProductTranslation } from "../catalog/localized-product";

type BreadcrumbsProps = {
  homeHref: string;
  catalogHref: string;
  homeLabel: string;
  catalogLabel: string;
  navLabel: string;
  title: string;
};

function Breadcrumbs({ homeHref, catalogHref, homeLabel, catalogLabel, navLabel, title, category }: BreadcrumbsProps & {
  category?: { id: string; label: string };
}) {
  const separator = <ChevronRight aria-hidden="true" className="size-3.5 shrink-0 rtl:rotate-180" />;
  const linkClass = "min-w-0 break-words rounded hover:underline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring";
  return (
    <nav aria-label={navLabel} className="mb-5 text-sm text-muted-foreground">
      <ol className="flex min-w-0 list-none flex-wrap items-center gap-x-2 gap-y-1">
        <li className="min-w-0">
          <Link href={homeHref} className={linkClass}>{homeLabel}</Link>
        </li>
        <li className="flex min-w-0 items-center gap-2">
          {separator}
          <Link href={catalogHref} className={linkClass}>{catalogLabel}</Link>
        </li>
        {category && (
          <li className="flex min-w-0 items-center gap-2">
            {separator}
            <Link
              href={catalogHref + "?" + new URLSearchParams({ category_id: category.id })}
              className={linkClass}
            >
              {category.label}
            </Link>
          </li>
        )}
        <li className="flex min-w-0 items-center gap-2">
          {separator}
          <span aria-current="page" className="min-w-0 break-words font-medium text-foreground">{title}</span>
        </li>
      </ol>
    </nav>
  );
}

async function VerifiedCategoryBreadcrumbs({ categoryId, locale, tenantSlug, ...props }: BreadcrumbsProps & {
  categoryId: string;
  locale: string;
  tenantSlug: string | null;
}) {
  let label: string | undefined;
  try {
    const options = await fetchCatalogSearchOptions(storefrontGraphql, locale, tenantSlug);
    const matches = options.categoryOptions.filter((option) => option?.value === categoryId);
    const value = matches.length === 1 ? matches[0].label : undefined;
    label = typeof value === "string" ? value.trim() || undefined : undefined;
  } catch {
    // The basic Product path remains useful if taxonomy is unavailable.
  }
  return <Breadcrumbs {...props} category={label ? { id: categoryId, label } : undefined} />;
}

export async function ProductBreadcrumbs({ product, locale, tenantSlug }: {
  product: Pick<StorefrontProductDetail, "translations" | "handle" | "primaryCategoryId">;
  locale: string;
  tenantSlug: string | null;
}) {
  const t = await forLocale(locale, "Product");
  const props: BreadcrumbsProps = {
    homeHref: localizedPath(locale),
    catalogHref: localizedPath(locale, "/products"),
    homeLabel: t("breadcrumbHome"),
    catalogLabel: t("breadcrumbCatalog"),
    navLabel: t("breadcrumbLabel"),
    title: storefrontProductTranslation(product, locale)?.title || product.handle || t("untitled"),
  };
  let categoryId: string | undefined;
  if (product.primaryCategoryId) {
    try {
      categoryId = parsePricingUuid(product.primaryCategoryId);
    } catch {
      // Only an owner-issued, non-nil ID may start a category lookup.
    }
  }

  if (!categoryId) return <Breadcrumbs {...props} />;
  return (
    <Suspense fallback={<Breadcrumbs {...props} />}>
      <VerifiedCategoryBreadcrumbs {...props} locale={locale} tenantSlug={tenantSlug} categoryId={categoryId} />
    </Suspense>
  );
}
