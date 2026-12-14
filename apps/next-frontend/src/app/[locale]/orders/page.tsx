/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

import type { Metadata } from "next";
import { setRequestLocale } from "@rustok/next-fluent/server";
import { buildRequestSeoMetadata } from "@/shared/seo/request-site.server";
import { resolveSeoPageContextForRoute } from "@/shared/seo/runtime";
import { OrdersHistoryView } from "@rustok/order-frontend";

interface OrdersIndexPageProps {
  params: Promise<{ locale: string }>;
}

export async function generateMetadata({
  params,
}: OrdersIndexPageProps): Promise<Metadata> {
  const { locale } = await params;
  const isRu = locale.toLowerCase().startsWith("ru");
  const path = "/orders";
  const seoResolution = await resolveSeoPageContextForRoute({
    locale,
    route: path,
  });

  return buildRequestSeoMetadata({
    locale,
    title: isRu ? "Заказы | RusToK" : "Orders | RusToK",
    description: isRu
      ? "Просмотр ваших заказов, отслеживание доставки и поиск по номеру"
      : "View your orders, track shipments, and lookup order status",
    path,
    context: seoResolution.context,
    noindex: true,
  });
}

export default async function OrdersIndexPage({
  params,
}: OrdersIndexPageProps) {
  const { locale } = await params;
  setRequestLocale(locale);
  return (
    <main className="min-h-screen bg-background">
      <OrdersHistoryView locale={locale} />
    </main>
  );
}
