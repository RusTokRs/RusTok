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
  newProducts: "new-products-v1",
} as const;

export interface ShopCatalogBlocks {
  categories?: ReactNode;
  newProducts?: ReactNode;
}

export interface PublishedShopCatalogSlots extends ShopCatalogBlocks {
  locale: string;
  allowCombined: boolean;
}
