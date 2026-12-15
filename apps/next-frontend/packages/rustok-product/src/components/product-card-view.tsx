/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

import Link from "@/shared/locale/shopper-navigation";
import { Package } from "lucide-react";
import type { StorefrontProductListItem } from "../api/types";
import { storefrontProductHref } from "../api/products";
import type { CatalogQuery } from "../catalog/pagination";

export interface ProductCardProps {
  product: Pick<StorefrontProductListItem, "id" | "title" | "handle" | "primaryImage"> &
    Partial<Pick<StorefrontProductListItem, "vendor" | "productType" | "tags" | "priceFrom">>;
  showPrice?: boolean;
  layout?: "grid" | "rail" | "list";
  locale: string;
  currencyCode?: string;
  catalogQuery?: CatalogQuery;
}

export function ProductCardView({
  product, locale, currencyCode, catalogQuery, showPrice = true, layout = "grid", labels,
}: ProductCardProps & {
  labels: { saleBadge: string; bundleBadge: string; fromPrice: string; unpriced: string };
}) {
  const tags = product.tags ?? [];
  const isBundle =
    product.productType?.toLowerCase() === "bundle" ||
    tags.some((tag) => tag.toLowerCase() === "bundle");
  const productUrl = storefrontProductHref(locale, product.handle, product.id, currencyCode, catalogQuery);
  const price = showPrice ? product.priceFrom : null;
  const rail = layout === "rail";
  const list = layout === "list";

  return (
    <article className="relative h-full min-w-0 overflow-hidden rounded-lg border border-border bg-card transition-colors hover:border-primary/50 focus-within:border-primary">
      <Link
        href={productUrl}
        className={`group flex h-full rounded-lg outline-offset-[-3px] focus-visible:outline-2 focus-visible:outline-ring ${rail ? "items-center gap-2 p-2" : list ? "items-start gap-3 p-3 sm:gap-5 sm:p-4" : "flex-col"}`}
      >
        <div className={`relative flex aspect-square items-center justify-center bg-muted/30 ${rail ? "size-12 shrink-0 overflow-hidden rounded" : list ? "size-24 shrink-0 overflow-hidden rounded p-2 sm:size-36 sm:p-3" : "p-3 sm:p-5"}`}>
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
            <Package aria-hidden="true" className={rail ? "size-6 text-muted-foreground" : "size-10 text-muted-foreground"} />
          )}
          {(price?.onSale || isBundle) && (
            <div className={list ? "absolute inset-x-1 top-1 flex flex-wrap gap-1" : "absolute inset-s-2 top-2 flex flex-wrap gap-1"}>
              {price?.onSale && (
                <span className="rounded bg-destructive px-1.5 py-0.5 text-xs font-medium text-destructive-foreground">
                  {labels.saleBadge}
                </span>
              )}
              {isBundle && (
                <span className="rounded bg-secondary px-1.5 py-0.5 text-xs font-medium text-secondary-foreground">
                  {labels.bundleBadge}
                </span>
              )}
            </div>
          )}
        </div>
        <div className={rail ? "flex min-w-0 flex-1 flex-col gap-1" : list
          ? "flex min-w-0 flex-1 flex-col gap-1 self-center sm:flex-row sm:justify-between sm:gap-4"
          : "flex flex-1 flex-col gap-1 p-3 sm:p-4"}>
          <div className="flex min-w-0 flex-col gap-1">
            {product.vendor && (
              <p className="break-words text-xs text-muted-foreground">{product.vendor}</p>
            )}
            <h3 className={`line-clamp-2 break-words font-semibold text-foreground group-hover:underline group-focus-visible:underline ${list ? "text-base" : "text-sm"}`}>
              {product.title}
            </h3>
            {tags.length > 0 && (
              <p className="truncate text-xs text-muted-foreground">
                {tags.slice(0, 3).map((tag) => `#${tag}`).join(" ")}
              </p>
            )}
          </div>
          {showPrice && (
            <div className={list
              ? "flex min-w-0 flex-wrap items-baseline gap-x-2 pt-1 sm:max-w-[40%] sm:justify-end sm:pt-0 sm:text-end"
              : "mt-auto flex flex-wrap items-baseline gap-x-2 pt-2"}>
              {price ? (
                <>
                  <span className="break-words text-sm font-bold tabular-nums text-foreground">
                    {labels.fromPrice} {price.amount} {price.currencyCode}
                  </span>
                  {price.onSale && price.compareAtAmount && (
                    <del className="text-xs tabular-nums text-muted-foreground">
                      {price.compareAtAmount} {price.currencyCode}
                    </del>
                  )}
                </>
              ) : (
                <p className="text-xs text-muted-foreground">
                  {labels.unpriced}
                </p>
              )}
            </div>
          )}
        </div>
      </Link>
    </article>
  );
}
