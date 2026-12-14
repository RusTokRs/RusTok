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

import { useEffect, useMemo, useState } from "react";
import Link from "@/shared/locale/shopper-navigation";
import { useStorefrontRouter as useRouter } from "@/shared/locale/shopper-navigation";
import {
  ArrowRight,
  Calendar,
  CheckCircle2,
  Clock,
  CreditCard,
  Package,
  Search,
  ShoppingBag,
  Truck,
  XCircle,
} from "lucide-react";
import { storefrontGraphql } from "@/shared/lib/graphql";
import { useStorefrontAuth } from "@/shared/lib/auth-session";
import { useStorefrontModuleEnabled } from "@/shared/lib/enabled-modules-context";
import { fetchStorefrontOrders } from "../api/order";
import type { OrderListResponse } from "../api/types";

export interface OrdersHistoryViewProps {
  locale?: string;
}

const PAGE_SIZE = 30;
const MAX_PAGE = 2_147_483_647;
const ORDER_TABS = [
  ["all", "Все заказы", "All Orders"],
  ["pending", "Ожидают", "Pending"],
  ["confirmed", "Подтверждены", "Confirmed"],
  ["paid", "Оплачены", "Paid"],
  ["shipped", "В пути", "Shipped"],
  ["delivered", "Доставлены", "Delivered"],
  ["cancelled", "Отменены", "Cancelled"],
  ["lookup", "Поиск по номеру", "Lookup by ID"],
] as const;
type TabType = (typeof ORDER_TABS)[number][0];
type Query = { tab: TabType; page: number; attempt: number };
type HistoryRead = {
  query: Query;
  scope: () => boolean;
  page: OrderListResponse | null;
};

export function OrdersHistoryView({ locale = "ru" }: OrdersHistoryViewProps) {
  const router = useRouter();
  const { token, tenantSlug, pending, ready, refused, isCurrent } = useStorefrontAuth();
  const productEnabled = useStorefrontModuleEnabled("product");
  const isRu = locale.toLowerCase().startsWith("ru");

  const [query, setQuery] = useState<Query>({ tab: "all", page: 1, attempt: 0 });
  const [read, setRead] = useState<HistoryRead | null>(null);
  const [searchQuery, setSearchQuery] = useState<string>("");
  const [lookupId, setLookupId] = useState<string>("");
  const [lookupError, setLookupError] = useState<string | null>(null);
  const { tab: activeTab, page } = query;
  const canRead = ready && !refused && Boolean(token && tenantSlug);
  const current = canRead && read && read.query === query && read.scope === isCurrent ? read : null;
  const isLoading = pending || (canRead && !current);

  useEffect(() => {
    if (!canRead || query.tab === "lookup" || !isCurrent()) return;
    let retired = false;
    void fetchStorefrontOrders(
      storefrontGraphql,
      { page: query.page, perPage: PAGE_SIZE, status: query.tab === "all" ? undefined : query.tab },
      tenantSlug,
      token,
    ).then((response) => {
      if (!retired && isCurrent()) {
        setRead({
          query,
          scope: isCurrent,
          page: response?.page === query.page && response.perPage === PAGE_SIZE ? response : null,
        });
      }
    });
    return () => { retired = true; };
  }, [canRead, isCurrent, query, tenantSlug, token]);

  const filteredOrders = useMemo(() => {
    const needle = searchQuery.trim().toLowerCase();
    return (current?.page?.items ?? []).filter((order) => !needle ||
      order.id.toLowerCase().includes(needle) ||
      order.trackingNumber?.toLowerCase().includes(needle) ||
      order.lineItems.some((item) => item.title.toLowerCase().includes(needle)));
  }, [current, searchQuery]);
  const showPrevious = page > 1;
  const showNext = current?.page?.hasNext === true && page < MAX_PAGE;

  const handleLookupSubmit = (e: React.FormEvent) => {
    e.preventDefault();
    const clean = lookupId.trim();
    if (!clean) {
      setLookupError(
        isRu ? "Пожалуйста, введите номер заказа" : "Please enter an order ID",
      );
      return;
    }
    setLookupError(null);
    router.push(`/${locale}/orders/${encodeURIComponent(clean)}`);
  };

  const getStatusBadge = (rawStatus: string) => {
    const status = rawStatus.toUpperCase();
    switch (status) {
      case "DELIVERED":
        return {
          label: isRu ? "Доставлен" : "Delivered",
          icon: CheckCircle2,
          className: "bg-emerald-500/10 text-emerald-600 dark:text-emerald-400",
        };
      case "SHIPPED":
        return {
          label: isRu ? "В пути" : "In Transit",
          icon: Truck,
          className: "bg-sky-500/10 text-sky-600 dark:text-sky-400",
        };
      case "PROCESSING":
        return {
          label: isRu ? "Сборка" : "Processing",
          icon: Package,
          className: "bg-amber-500/10 text-amber-600 dark:text-amber-400",
        };
      case "PAID":
        return {
          label: isRu ? "Оплачен" : "Paid",
          icon: CreditCard,
          className: "bg-indigo-500/10 text-indigo-600 dark:text-indigo-400",
        };
      case "CONFIRMED":
        return {
          label: isRu ? "Подтвержден" : "Confirmed",
          icon: CheckCircle2,
          className: "bg-blue-500/10 text-blue-600 dark:text-blue-400",
        };
      case "CANCELLED":
        return {
          label: isRu ? "Отменен" : "Cancelled",
          icon: XCircle,
          className: "bg-destructive/10 text-destructive",
        };
      case "PENDING":
        return {
          label: isRu ? "Ожидает подтверждения" : "Awaiting confirmation",
          icon: Clock,
          className: "bg-primary/10 text-primary",
        };
      default:
        return {
          label: isRu ? "Статус не подтверждён" : "Status not confirmed",
          icon: Clock,
          className: "bg-primary/10 text-primary",
        };
    }
  };

  return (
    <div className="mx-auto max-w-7xl px-4 py-10 sm:px-6 lg:px-8">
      {/* Top Header */}
      <div className="mb-8 flex flex-col md:flex-row md:items-end justify-between gap-4 border-b border-border pb-6">
        <div>
          <div className="flex items-center gap-2 text-xs font-bold uppercase tracking-wider text-primary">
            <ShoppingBag className="h-4 w-4" />
            <span>{isRu ? "Личный кабинет" : "Customer Portal"}</span>
          </div>
          <h1 className="mt-2 text-2xl font-extrabold tracking-tight text-foreground sm:text-3xl">
            {isRu ? "История заказов" : "Order History"}
          </h1>
          <p className="mt-1 text-sm text-muted-foreground">
            {isRu
              ? "Отслеживайте статус активных доставок и просматривайте историю предыдущих покупок"
              : "Track active shipments, verify delivery status, and review past orders"}
          </p>
        </div>

        {/* Quick Search in list */}
        <div className="w-full md:w-72">
          <div className="relative">
            <Search className="absolute left-3.5 top-1/2 h-4 w-4 -translate-y-1/2 text-muted-foreground" />
            <input
              type="search"
              aria-label={isRu ? "Поиск на этой странице" : "Search this page"}
              disabled={!canRead || activeTab === "lookup"}
              value={searchQuery}
              onChange={(e) => setSearchQuery(e.target.value)}
              placeholder={
                isRu ? "Поиск на этой странице…" : "Search this page…"
              }
              className="h-10 w-full rounded-xl border border-border bg-card pl-10 pr-4 text-xs font-medium text-foreground placeholder:text-muted-foreground focus:border-primary focus:outline-none focus:ring-1 focus:ring-primary shadow-xs"
            />
          </div>
        </div>
      </div>

      {/* Tabs Row */}
      <div className="mb-8 flex flex-wrap items-center gap-2 border-b border-border/60 pb-3">
        {ORDER_TABS.map(([id, ru, en]) => {
          const tab = { id, label: isRu ? ru : en };
          const isActive = activeTab === tab.id;
          return (
            <button
              key={tab.id}
              type="button"
              aria-pressed={isActive}
              disabled={tab.id !== "lookup" && !canRead}
              onClick={() => {
                if (tab.id !== activeTab) {
                  setSearchQuery("");
                  setQuery({ tab: tab.id, page: 1, attempt: 0 });
                }
              }}
              className={`rounded-xl px-4 py-2 text-xs font-semibold transition cursor-pointer ${
                isActive
                  ? "bg-primary text-primary-foreground shadow-xs"
                  : "bg-card text-muted-foreground hover:bg-muted hover:text-foreground border border-border"
              }`}
            >
              {tab.label}
            </button>
          );
        })}
      </div>

      {/* Lookup Tab Panel */}
      {activeTab === "lookup" ? (
        <div className="mx-auto max-w-xl rounded-3xl border border-border bg-card p-8 sm:p-10 shadow-xs text-center">
          <div className="mx-auto mb-4 flex h-12 w-12 items-center justify-center rounded-2xl bg-primary/10 text-primary">
            <Search className="h-6 w-6" />
          </div>
          <h2 className="text-xl font-bold text-foreground">
            {isRu ? "Отследить заказ по номеру" : "Track Order by ID"}
          </h2>
          <p className="mt-2 text-xs text-muted-foreground leading-relaxed">
            {isRu
              ? "Введите номер с экрана подтверждения. Детали заказа доступны владельцу после входа."
              : "Enter the number from your confirmation screen. Order details require the buyer account."}
          </p>

          <form onSubmit={handleLookupSubmit} className="mt-6 space-y-4">
            <div>
              <input
                type="text"
                value={lookupId}
                onChange={(e) => setLookupId(e.target.value)}
                placeholder={
                  isRu
                    ? "Например: a1b2c3d4-e5f6-7890-..."
                    : "e.g. a1b2c3d4-e5f6-7890-..."
                }
                className="h-11 w-full rounded-xl border border-border bg-background px-4 font-mono text-xs text-foreground placeholder:text-muted-foreground focus:border-primary focus:outline-none focus:ring-1 focus:ring-primary text-center"
              />
              {lookupError && (
                <p className="mt-1.5 text-xs text-destructive">{lookupError}</p>
              )}
            </div>

            <button
              type="submit"
              className="inline-flex h-11 w-full items-center justify-center gap-2 rounded-xl bg-primary px-6 text-sm font-semibold text-primary-foreground hover:bg-primary/90 transition shadow-xs cursor-pointer"
            >
              <span>{isRu ? "Перейти к отслеживанию" : "Open Tracking Page"}</span>
              <ArrowRight className="h-4 w-4" />
            </button>
          </form>
        </div>
      ) : isLoading ? (
        /* Loading skeleton */
        <div className="space-y-4">
          {[1, 2, 3].map((i) => (
            <div
              key={i}
              className="rounded-3xl border border-border bg-card p-6 animate-pulse"
            >
              <div className="flex justify-between items-center mb-4">
                <div className="h-4 w-32 bg-muted rounded-md" />
                <div className="h-6 w-24 bg-muted rounded-full" />
              </div>
              <div className="h-12 bg-muted/50 rounded-xl" />
            </div>
          ))}
        </div>
      ) : !canRead ? (
        <p role="status" className="rounded-xl border border-border bg-card p-5 text-sm">
          {isRu ? "Войдите в аккаунт этого магазина, чтобы открыть историю заказов."
            : "Sign in to this storefront to view your order history."}
        </p>
      ) : current?.page === null ? (
        <div role="alert" className="space-y-3 rounded-xl border border-destructive/50 bg-card p-5 text-sm">
          <p>{isRu ? "Не удалось загрузить историю заказов." : "Could not load order history."}</p>
          <button type="button" className="rounded-lg border border-border px-3 py-2"
            onClick={() => setQuery((previous) => ({ ...previous, attempt: previous.attempt + 1 }))}>
            {isRu ? "Повторить" : "Retry"}
          </button>
        </div>
      ) : filteredOrders.length === 0 ? (
        /* Empty State */
        <div className="rounded-3xl border border-dashed border-border bg-card p-12 text-center">
          <div className="mx-auto mb-4 flex h-14 w-14 items-center justify-center rounded-2xl bg-muted text-muted-foreground">
            <Package className="h-7 w-7" />
          </div>
          <h2 className="text-xl font-bold text-foreground">
            {isRu ? "Заказы не найдены" : "No Orders Found"}
          </h2>
          <p className="mx-auto mt-2 max-w-md text-xs text-muted-foreground">
            {searchQuery
              ? isRu
                ? "По вашему поисковому запросу ничего не найдено. Попробуйте изменить параметры."
                : "No orders match your search criteria. Try a different keyword."
              : isRu
              ? "На этой странице нет заказов с выбранным статусом."
              : "No orders on this page match the selected status."}
          </p>
          {productEnabled && <div className="mt-6">
            <Link
              href={`/${locale}/products`}
              className="inline-flex h-11 items-center justify-center gap-2 rounded-xl bg-primary px-6 text-sm font-semibold text-primary-foreground hover:bg-primary/90 transition shadow-xs"
            >
              {isRu ? "Перейти в каталог" : "Browse Products"}
            </Link>
          </div>}
        </div>
      ) : (
        /* Orders List */
        <div className="space-y-6">
          {filteredOrders.map((order) => {
            const badge = getStatusBadge(order.status);
            const BadgeIcon = badge.icon;
            const currencyCode = order.currencyCode;
            const total = order.totalAmount;

            return (
              <div
                key={order.id}
                className="overflow-hidden rounded-3xl border border-border bg-card shadow-xs transition hover:border-primary/40"
              >
                {/* Order Card Top Bar */}
                <div className="flex flex-wrap items-center justify-between gap-4 border-b border-border/70 bg-muted/20 px-6 py-4">
                  <div className="flex flex-wrap items-center gap-3">
                    <div>
                      <span className="text-[11px] font-semibold text-muted-foreground block">
                        {isRu ? "Номер заказа" : "Order ID"}
                      </span>
                      <span className="break-all font-mono text-sm font-bold text-foreground">
                        #{order.id}
                      </span>
                    </div>

                    <div className="h-6 w-px bg-border hidden sm:block" />

                    <div>
                      <span className="text-[11px] font-semibold text-muted-foreground block">
                        {isRu ? "Дата оформления" : "Order Date"}
                      </span>
                      <span className="text-xs font-medium text-foreground flex items-center gap-1.5">
                        <Calendar className="h-3 w-3 text-muted-foreground" />
                        {new Date(order.createdAt).toLocaleDateString(locale, {
                          year: "numeric",
                          month: "short",
                          day: "numeric",
                        })}
                      </span>
                    </div>
                  </div>

                  <div className="flex items-center gap-3">
                    <span
                      className={`inline-flex items-center gap-1.5 rounded-full px-3 py-1 text-xs font-bold ${badge.className}`}
                    >
                      <BadgeIcon className="h-3.5 w-3.5" />
                      <span>{badge.label}</span>
                    </span>

                    <Link
                      href={`/${locale}/orders/${encodeURIComponent(order.id)}`}
                      className="inline-flex h-9 items-center justify-center gap-1.5 rounded-xl bg-primary px-4 text-xs font-semibold text-primary-foreground hover:bg-primary/90 transition shadow-xs cursor-pointer"
                    >
                      <span>{isRu ? "Трекер заказа" : "Track Order"}</span>
                      <ArrowRight className="h-3.5 w-3.5" />
                    </Link>
                  </div>
                </div>

                {/* Order Items Preview */}
                <div className="p-6">
                  <div className="grid grid-cols-1 gap-6 lg:grid-cols-12 items-center">
                    {/* Items List (8 cols) */}
                    <div className="lg:col-span-8 space-y-3">
                      {order.lineItems.slice(0, 3).map((item) => (
                        <div
                          key={item.id}
                          className="flex items-center justify-between text-xs"
                        >
                          <div className="flex items-center gap-2.5">
                            <div className="flex h-7 w-7 shrink-0 items-center justify-center rounded-lg bg-muted text-muted-foreground">
                              <Package className="h-3.5 w-3.5" />
                            </div>
                            <span className="font-semibold text-foreground">
                              {item.title}
                            </span>
                            <span className="text-muted-foreground font-mono">
                              × {item.quantity}
                            </span>
                          </div>
                          <span className="font-medium text-foreground">
                            {item.totalPrice}{" "}
                            {item.currencyCode}
                          </span>
                        </div>
                      ))}

                      {order.lineItems.length > 3 && (
                        <p className="text-xs text-muted-foreground italic">
                          {isRu
                            ? `... и ещё ${order.lineItems.length - 3} поз.`
                            : `... and ${order.lineItems.length - 3} more items`}
                        </p>
                      )}
                    </div>

                    {/* Financial Summary & Delivery info (4 cols) */}
                    <div className="lg:col-span-4 border-t lg:border-t-0 lg:border-l border-border pt-4 lg:pt-0 lg:pl-6 space-y-2 text-right">
                      <div>
                        <span className="text-xs text-muted-foreground block">
                          {isRu ? "Сумма заказа" : "Order total"}
                        </span>
                        <span className="text-lg font-extrabold text-primary">
                          {total} {currencyCode}
                        </span>
                      </div>

                      {order.carrier && (
                        <div className="text-xs text-muted-foreground flex items-center justify-end gap-1.5">
                          <Truck className="h-3.5 w-3.5" />
                          <span>{order.carrier}</span>
                        </div>
                      )}
                    </div>
                  </div>
                </div>
              </div>
            );
          })}
        </div>
      )}
      {activeTab !== "lookup" && canRead && (showPrevious || showNext) && (
        <nav aria-label={isRu ? "Страницы заказов" : "Order pages"}
          className="mt-6 flex flex-wrap items-center justify-center gap-3 border-t border-border pt-4 text-sm">
          <button type="button" disabled={!showPrevious || isLoading}
            className="rounded-lg border border-border px-3 py-2 disabled:opacity-50"
            onClick={() => { setSearchQuery(""); setQuery({ tab: activeTab, page: page - 1, attempt: 0 }); }}>
            {isRu ? "Назад" : "Previous"}
          </button>
          <span aria-current="page">{isRu ? `Страница ${page}` : `Page ${page}`}</span>
          <button type="button" disabled={!showNext || isLoading}
            className="rounded-lg border border-border px-3 py-2 disabled:opacity-50"
            onClick={() => { setSearchQuery(""); setQuery({ tab: activeTab, page: page + 1, attempt: 0 }); }}>
            {isRu ? "Дальше" : "Next"}
          </button>
        </nav>
      )}
    </div>
  );
}
