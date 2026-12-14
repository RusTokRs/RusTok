/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

import { forLocale } from "@rustok/next-fluent/server";
import { ProductCardView, type ProductCardProps } from "./product-card-view";

export async function ProductCard(props: ProductCardProps) {
  const catalog = await forLocale(props.locale, "Catalog");
  const product = await forLocale(props.locale, "Product");
  return (
    <ProductCardView
      {...props}
      labels={{
        saleBadge: catalog("saleBadge"),
        bundleBadge: catalog("bundleBadge"),
        fromPrice: catalog("fromPrice"),
        unpriced: product("pricingUnpriced"),
      }}
    />
  );
}
