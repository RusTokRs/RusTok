/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

import { buildShopMetadata, renderShop } from "@/features/shop/render-shop";
import { DEFAULT_SHOP_SEGMENT } from "@/features/shop/routes";

type ShopPageProps = { params: Promise<{ locale: string }> };

export async function generateMetadata({ params }: ShopPageProps) {
  const { locale } = await params;
  return buildShopMetadata(locale, DEFAULT_SHOP_SEGMENT);
}

export default async function ShopPage({ params }: ShopPageProps) {
  const { locale } = await params;
  return renderShop(locale, DEFAULT_SHOP_SEGMENT);
}
