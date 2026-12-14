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

type ShopAliasProps = { params: Promise<{ locale: string; shopSegment: string }> };

export async function generateMetadata({ params }: ShopAliasProps) {
  const { locale, shopSegment } = await params;
  return buildShopMetadata(locale, shopSegment);
}

export default async function ShopAliasPage({ params }: ShopAliasProps) {
  const { locale, shopSegment } = await params;
  return renderShop(locale, shopSegment);
}
