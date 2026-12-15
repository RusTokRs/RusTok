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
  category?: VerifiedProductCategory;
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
              href={category.href}
              prefetch={false}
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

interface VerifiedProductCategory {
  href: string;
  label: string;
}

/** Single directory read shared by both Product detail navigation surfaces. */
export async function readVerifiedProductCategory(
  primaryCategoryId: string | null | undefined,
  locale: string,
  tenantSlug: string | null,
): Promise<VerifiedProductCategory | null> {
  if (!primaryCategoryId) return null;
  try {
    const id = parsePricingUuid(primaryCategoryId);
    const options = await fetchCatalogSearchOptions(storefrontGraphql, locale, tenantSlug);
    const matches = options.categoryOptions.filter((option) => option?.value === id);
    if (matches.length !== 1) return null;
    const label = typeof matches[0].label === "string" ? matches[0].label.trim() : "";
    if (!label || label.toLowerCase() === id) return null;
    return {
      href: localizedPath(locale, "/products") + "?" + new URLSearchParams({ category_id: id }),
      label,
    };
  } catch {
    return null;
  }
}

async function VerifiedCategoryBreadcrumbs({ category, ...props }: BreadcrumbsProps & {
  category: Promise<VerifiedProductCategory | null>;
}) {
  return <Breadcrumbs {...props} category={await category ?? undefined} />;
}

export async function ProductCategoryMetadata({ category, locale }: {
  category: Promise<VerifiedProductCategory | null>;
  locale: string;
}) {
  const verified = await category;
  if (!verified) return null;
  const t = await forLocale(locale, "Product");
  return (
    <p className="text-sm text-muted-foreground [overflow-wrap:anywhere]">
      {t("primaryCategoryLabel")}{" "}
      <Link href={verified.href} prefetch={false} className="rounded text-foreground underline underline-offset-2 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring">
        <bdi>{verified.label}</bdi>
      </Link>
    </p>
  );
}

export async function ProductBreadcrumbs({ product, locale, category }: {
  product: Pick<StorefrontProductDetail, "translations" | "handle">;
  locale: string;
  category: Promise<VerifiedProductCategory | null>;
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
  return (
    <Suspense fallback={<Breadcrumbs {...props} />}>
      <VerifiedCategoryBreadcrumbs {...props} category={category} />
    </Suspense>
  );
}
