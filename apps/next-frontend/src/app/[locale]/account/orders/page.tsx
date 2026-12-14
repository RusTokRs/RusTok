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
import { ModuleGuard } from "@/app/providers/module-guard";

interface AccountOrdersPageProps {
  params: Promise<{ locale: string }>;
}

export async function generateMetadata({
  params,
}: AccountOrdersPageProps): Promise<Metadata> {
  const { locale } = await params;
  const isRu = locale.toLowerCase().startsWith("ru");
  const path = "/account/orders";
  const seoResolution = await resolveSeoPageContextForRoute({
    locale,
    route: path,
  });

  return buildRequestSeoMetadata({
    locale,
    title: isRu ? "История заказов | RusToK" : "Order History | RusToK",
    description: isRu
      ? "Просмотр ваших покупок, отслеживание статуса доставки и повтор заказов"
      : "View your order history, delivery tracking, and purchase receipts",
    path,
    context: seoResolution.context,
    noindex: true,
  });
}

export default async function AccountOrdersPage({
  params,
}: AccountOrdersPageProps) {
  const { locale } = await params;
  setRequestLocale(locale);
  return (
    <ModuleGuard slug="order">
      <main className="min-h-screen bg-background">
        <OrdersHistoryView locale={locale} />
      </main>
    </ModuleGuard>
  );
}
