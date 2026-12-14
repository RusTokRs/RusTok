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
export const SHOP_CATALOG_CATEGORY_ATTRIBUTE = "data-rustok-shop-category";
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

export interface ShopArrival {
  count: ShopNewProductCount;
  categoryId: string | null;
}

export function readShopArrival(marker: string | null, category: string | null): ShopArrival | null {
  const slot = SHOP_NEW_PRODUCT_SLOTS.find((entry) => entry.marker === marker);
  if (!slot) return null;
  if (category === null || category === "") return { count: slot.count, categoryId: null };
  if (category.length !== 36 || category === "00000000-0000-0000-0000-000000000000" ||
      !/^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/.test(category)) return null;
  return { count: slot.count, categoryId: category };
}

export interface ShopCatalogBlocks {
  categories?: ReactNode;
  newProducts?: (arrival: ShopArrival) => ReactNode;
}

export interface PublishedShopCatalogSlots {
  categories?: ReactNode;
  newProducts?: ReactNode;
  arrival: ShopArrival | null;
  locale: string;
  allowCombined: boolean;
}
