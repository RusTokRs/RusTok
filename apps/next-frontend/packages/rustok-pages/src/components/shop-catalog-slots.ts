/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

import type { ReactNode } from "react";

export const SHOP_CATALOG_ATTRIBUTE = "data-rustok-shop-catalog";
export const SHOP_CATALOG_MARKERS = {
  combined: "v1",
  categories: "categories-v1",
} as const;

export const SHOP_NEW_PRODUCT_SLOTS = [
  { marker: "new-products-4-v1", count: 4 },
  { marker: "new-products-v1", count: 8 },
  { marker: "new-products-12-v1", count: 12 },
] as const;
export type ShopNewProductCount = (typeof SHOP_NEW_PRODUCT_SLOTS)[number]["count"];

export interface ShopCatalogBlocks {
  categories?: ReactNode;
  newProducts?: (count: ShopNewProductCount, fetchLimit: ShopNewProductCount) => ReactNode;
}

export interface PublishedShopCatalogSlots {
  categories?: ReactNode;
  newProducts: Partial<Record<ShopNewProductCount, ReactNode>>;
  locale: string;
  allowCombined: boolean;
}
