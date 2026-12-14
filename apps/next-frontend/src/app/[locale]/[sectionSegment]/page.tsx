/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

import { getStorefrontTenantSlug } from "@/shared/api/modules";
import { buildShopMetadata, renderShop } from "@/features/shop/render-shop";
import { resolveShopRoute } from "@/features/shop/routes";
import { renderSectionIndex, sectionIndexMetadata } from "@/features/section-home/render";
import { resolveSectionIndex, type SectionQuery } from "@/features/section-home/routes";
import { notFound } from "next/navigation";

interface AliasProps {
  params: Promise<{ locale: string; sectionSegment: string }>;
  searchParams: Promise<SectionQuery>;
}

async function resolveAlias(locale: string, segment: string) {
  const [section, shop] = await Promise.all([
    resolveSectionIndex(locale, segment),
    resolveShopRoute(getStorefrontTenantSlug(), locale, segment),
  ]);
  if (Boolean(section) === Boolean(shop)) notFound();
  return section ? "section" : "shop";
}

export async function generateMetadata({ params }: AliasProps) {
  const { locale, sectionSegment } = await params;
  return await resolveAlias(locale, sectionSegment) === "section"
    ? sectionIndexMetadata(locale, sectionSegment)
    : buildShopMetadata(locale, sectionSegment);
}

export default async function AliasPage({ params, searchParams }: AliasProps) {
  const { locale, sectionSegment } = await params;
  return await resolveAlias(locale, sectionSegment) === "section"
    ? renderSectionIndex(locale, sectionSegment, await searchParams)
    : renderShop(locale, sectionSegment);
}
