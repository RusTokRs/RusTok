/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

"use client";

import React from "react";
import { DataTableStatic } from "@iu/StaticGrid";
import type { PricingProductDetail } from "../types";
import { pricingVariantView } from "../core";

const priceHeaderClassName =
  "bg-muted/40 px-4 py-3 text-xs font-semibold uppercase tracking-wider text-muted-foreground";

export function PricingProductDetailView({
  product,
  locale = "en",
}: {
  product: PricingProductDetail;
  locale?: string | null;
}): React.JSX.Element {
  const isRu = locale === "ru";
  const translation =
    product.translations.find((t) => t.locale === locale) ||
    product.translations[0];
  const title = translation?.title || product.id;
  const description = translation?.description;
  const priceMatrixLabel = isRu
    ? "Матрица цен вариантов"
    : "Variant Price Matrix";
  const rows = product.variants.map((variant) => ({
    variant,
    ...pricingVariantView(variant, product.resolutionContext),
  }));

  return (
    <div className="space-y-6 rounded-[2rem] border border-border bg-card p-6 shadow-sm sm:p-8">
      <div>
        <div className="flex items-center gap-2">
          <span className="rounded-full border border-border px-3 py-1 font-mono text-xs text-muted-foreground uppercase">
            {product.productType || "Product"}
          </span>
          <span className="rounded-full bg-emerald-100 px-3 py-1 text-xs font-semibold text-emerald-800 dark:bg-emerald-900/30 dark:text-emerald-400 capitalize">
            {product.status}
          </span>
        </div>
        <h2 className="mt-3 text-2xl font-bold text-card-foreground sm:text-3xl">
          {title}
        </h2>
        {description && (
          <p className="mt-2 max-w-3xl text-sm leading-6 text-muted-foreground">
            {description}
          </p>
        )}
      </div>

      <div className="space-y-4">
        <h3 className="text-sm font-semibold text-card-foreground uppercase tracking-[0.14em]">
          {priceMatrixLabel}
        </h3>

        <DataTableStatic
          rows={rows}
          pagination={rows.length > 20
            ? { mode: "local", pageSize: 20, allowInfiniteScroll: true, scopeKey: product.id }
            : undefined}
          stickyHeader
          stickyStartColumn="variant"
          getRowKey={({ variant }) => variant.id}
          className="rounded-2xl border-border"
          rowClassName="hover:bg-muted/20"
          ariaLabel={priceMatrixLabel}
          emptyState={isRu ? "Нет вариантов." : "No variants."}
          columns={[
            {
              id: "variant",
              header: isRu ? "Вариант" : "Variant",
              headerClassName: priceHeaderClassName,
              cellClassName: "px-4 py-3 font-medium text-card-foreground",
              cell: ({ variant }) => variant.title,
            },
            {
              id: "sku",
              header: "SKU",
              headerClassName: priceHeaderClassName,
              cellClassName:
                "px-4 py-3 font-mono text-xs text-muted-foreground",
              cell: ({ variant }) => variant.sku,
            },
            {
              id: "base-price",
              header: isRu ? "Базовая цена" : "Base Price",
              headerClassName: priceHeaderClassName,
              cellClassName: "px-4 py-3 text-muted-foreground",
              cell: ({ basePrice }) =>
                basePrice
                  ? `${basePrice.amount} ${basePrice.currencyCode}`
                  : "—",
            },
            {
              id: "effective-price",
              header: isRu ? "Эффективная цена" : "Effective Price",
              headerClassName: priceHeaderClassName,
              cellClassName: "px-4 py-3",
              cell: ({ effective }) =>
                effective ? (
                  <div className="flex items-baseline gap-2">
                    <span className="font-semibold text-primary text-base">
                      {effective.amount} {effective.currencyCode}
                    </span>
                    {effective.compareAtAmount && (
                      <span className="text-xs text-muted-foreground line-through">
                        {effective.compareAtAmount}
                      </span>
                    )}
                    {effective.onSale && effective.discountPercent != null && (
                      <span className="rounded-full bg-rose-100 px-2 py-0.5 text-[10px] font-semibold text-rose-700 dark:bg-rose-900/30 dark:text-rose-400">
                        -{effective.discountPercent}%
                      </span>
                    )}
                  </div>
                ) : (
                  "—"
                ),
            },
            {
              id: "status",
              header: isRu ? "Статус" : "Status",
              headerClassName: priceHeaderClassName,
              cellClassName: "px-4 py-3",
              cell: ({ effective, onSale }) =>
                onSale ? (
                  <span className="inline-flex rounded-full bg-emerald-100 px-2.5 py-0.5 text-xs font-semibold text-emerald-800 dark:bg-emerald-900/30 dark:text-emerald-400">
                    {isRu ? "Распродажа" : "On Sale"}
                  </span>
                ) : (
                  <span className="inline-flex rounded-full bg-muted px-2.5 py-0.5 text-xs text-muted-foreground">
                    {effective ? (isRu ? "Стандарт" : "Standard") : "—"}
                  </span>
                ),
            },
          ]}
        />
      </div>
    </div>
  );
}
