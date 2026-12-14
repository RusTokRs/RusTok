/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

import Link from "next/link";
import { Package } from "lucide-react";
import { forLocale } from "@rustok/next-fluent/server";
import type { StorefrontProductListItem } from "../api/types";
import { storefrontProductHref } from "../api/products";
import type { CatalogQuery } from "../catalog/pagination";

interface ProductCardProps {
  product: Pick<StorefrontProductListItem, "id" | "title" | "handle" | "primaryImage"> &
    Partial<Pick<StorefrontProductListItem, "vendor" | "productType" | "tags" | "priceFrom">>;
  showPrice?: boolean;
  locale: string;
  currencyCode?: string;
  catalogQuery?: CatalogQuery;
}

export async function ProductCard({
  product, locale, currencyCode, catalogQuery, showPrice = true,
}: ProductCardProps) {
  const t = await forLocale(locale, "Catalog");
  const productText = await forLocale(locale, "Product");
  const tags = product.tags ?? [];
  const isBundle =
    product.productType?.toLowerCase() === "bundle" ||
    tags.some((tag) => tag.toLowerCase() === "bundle");
  const productUrl = storefrontProductHref(locale, product.handle, product.id, currencyCode, catalogQuery);
  const price = showPrice ? product.priceFrom : null;

  return (
    <article className="relative h-full min-w-0 overflow-hidden rounded-lg border border-border bg-card transition-colors hover:border-primary/50 focus-within:border-primary">
      <Link
        href={productUrl}
        className="group flex h-full flex-col rounded-lg outline-offset-[-3px] focus-visible:outline-2 focus-visible:outline-ring"
      >
        <div className="relative flex aspect-square items-center justify-center bg-muted/30 p-3 sm:p-5">
          {product.primaryImage?.url ? (
            // Product media is resolved by the owner and may use a tenant-specific CDN.
            // eslint-disable-next-line @next/next/no-img-element
            <img
              src={product.primaryImage.url}
              alt={product.primaryImage.altText ?? ""}
              loading="lazy"
              className="h-full w-full object-contain"
            />
          ) : (
            <Package aria-hidden="true" className="size-10 text-muted-foreground" />
          )}
          {(price?.onSale || isBundle) && (
            <div className="absolute inset-s-2 top-2 flex flex-wrap gap-1">
              {price?.onSale && (
                <span className="rounded bg-destructive px-1.5 py-0.5 text-xs font-medium text-destructive-foreground">
                  {t("saleBadge")}
                </span>
              )}
              {isBundle && (
                <span className="rounded bg-secondary px-1.5 py-0.5 text-xs font-medium text-secondary-foreground">
                  {t("bundleBadge")}
                </span>
              )}
            </div>
          )}
        </div>
        <div className="flex flex-1 flex-col gap-1 p-3 sm:p-4">
          {product.vendor && (
            <p className="break-words text-xs text-muted-foreground">{product.vendor}</p>
          )}
          <h3 className="line-clamp-2 break-words text-sm font-semibold text-foreground group-hover:underline group-focus-visible:underline">
            {product.title}
          </h3>
          {tags.length > 0 && (
            <p className="truncate text-xs text-muted-foreground">
              {tags.slice(0, 3).map((tag) => `#${tag}`).join(" ")}
            </p>
          )}
          {showPrice && (
            <div className="mt-auto flex flex-wrap items-baseline gap-x-2 pt-2">
              {price ? (
                <>
                  <span className="break-words text-sm font-bold tabular-nums text-foreground">
                    {t("fromPrice")} {price.amount} {price.currencyCode}
                  </span>
                  {price.onSale && price.compareAtAmount && (
                    <del className="text-xs tabular-nums text-muted-foreground">
                      {price.compareAtAmount} {price.currencyCode}
                    </del>
                  )}
                </>
              ) : (
                <p className="text-xs text-muted-foreground">
                  {productText("pricingUnpriced")}
                </p>
              )}
            </div>
          )}
        </div>
      </Link>
    </article>
  );
}
