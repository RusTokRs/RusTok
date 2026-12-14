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

import { useMemo, useState } from "react";
import Link from "next/link";
import {
  ArrowLeft,
  CheckCircle2,
  Clock,
  Copy,
  CreditCard,
  MapPin,
  Package,
  Printer,
  Truck,
  XCircle,
} from "lucide-react";
import type { Order, OrderMetadataParsed } from "../api/types";

export interface OrderViewProps {
  order: Order | null;
  orderId: string;
  locale?: string;
}

export function OrderView({
  order,
  orderId,
  locale = "ru",
}: OrderViewProps) {
  const isRu = locale.toLowerCase().startsWith("ru");
  const [copiedTracking, setCopiedTracking] = useState(false);

  // Parse order metadata if available
  const parsedMetadata: OrderMetadataParsed | null = useMemo(() => {
    if (!order?.metadata) return null;
    try {
      return JSON.parse(order.metadata);
    } catch {
      return null;
    }
  }, [order?.metadata]);

  const status = order?.status.trim().toUpperCase();
  const isCancelled = status === "CANCELLED";
  const events = [
    { key: "created", title: isRu ? "Заказ создан" : "Order created", date: order?.createdAt },
    { key: "confirmed", title: isRu ? "Заказ подтверждён" : "Order confirmed", date: order?.confirmedAt },
    { key: "paid", title: isRu ? "Оплата зафиксирована" : "Payment recorded", date: order?.paidAt },
    { key: "shipped", title: isRu ? "Отправка зафиксирована" : "Shipment recorded", date: order?.shippedAt },
    { key: "delivered", title: isRu ? "Доставка зафиксирована" : "Delivery recorded", date: order?.deliveredAt },
    { key: "cancelled", title: isRu ? "Заказ отменён" : "Order cancelled", date: order?.cancelledAt },
  ].filter((event) => event.date && Number.isFinite(Date.parse(event.date)));

  const handleCopyTracking = async (code: string) => {
    try {
      await navigator.clipboard.writeText(code);
      setCopiedTracking(true);
      setTimeout(() => setCopiedTracking(false), 2000);
    } catch {
      setCopiedTracking(false);
    }
  };

  const handlePrint = () => {
    if (typeof window !== "undefined") {
      window.print();
    }
  };

  const currencyCode = order?.currencyCode ?? "";
  const hasPositiveAmount = (amount?: string) =>
    !!amount && /^\d+(?:\.\d+)?$/.test(amount) && /[1-9]/.test(amount);

  const customerName =
    parsedMetadata?.customer?.fullName ||
    (isRu ? "Покупатель" : "Customer");
  const customerEmail = parsedMetadata?.customer?.email || "";
  const customerPhone = parsedMetadata?.customer?.phone || "";

  const shippingCity = parsedMetadata?.shippingAddress?.city || "";
  const shippingStreet = parsedMetadata?.shippingAddress?.streetAddress || "";
  const shippingCountry =
    parsedMetadata?.shippingAddress?.countryCode || "";
  const shippingPostal = parsedMetadata?.shippingAddress?.postalCode || "";

  const paymentMethodLabel = useMemo(() => {
    const raw =
      order?.paymentMethod ||
      parsedMetadata?.paymentMethod;
    switch (raw?.toLowerCase()) {
      case "cod":
        return isRu ? "Оплата при получении (COD)" : "Cash on Delivery";
      case "transfer":
        return isRu ? "Банковский перевод" : "Bank Transfer";
      case "card":
        return isRu ? "Банковская карта онлайн" : "Credit or Debit Card";
      default:
        return raw;
    }
  }, [order?.paymentMethod, parsedMetadata?.paymentMethod, isRu]);

  const trackingNumber = order?.trackingNumber?.trim() || null;
  const carrier = order?.carrier?.trim() || null;

  // Fallback if order not found in DB
  if (!order) {
    return (
      <div className="mx-auto max-w-4xl px-4 py-16 sm:px-6">
        <div className="rounded-3xl border border-dashed border-border bg-card p-10 text-center">
          <div className="mx-auto mb-4 flex h-14 w-14 items-center justify-center rounded-2xl bg-muted text-muted-foreground">
            <Package className="h-7 w-7" />
          </div>
          <h1 className="text-2xl font-bold text-foreground">
            {isRu ? "Заказ не найден" : "Order Not Found"}
          </h1>
          <p className="mx-auto mt-2 max-w-md text-sm text-muted-foreground">
            {isRu
              ? `Заказ с номером ${orderId} не найден в текущей системе или требует авторизации владельца.`
              : `Order with ID ${orderId} was not found or requires account authorization.`}
          </p>
          <div className="mt-6 flex flex-wrap items-center justify-center gap-3">
            <Link
              href={`/${locale}/products`}
              className="inline-flex h-11 items-center justify-center gap-2 rounded-xl bg-primary px-6 text-sm font-semibold text-primary-foreground hover:bg-primary/90 transition shadow-xs"
            >
              <ArrowLeft className="h-4 w-4" />
              {isRu ? "Перейти в каталог" : "Browse Catalog"}
            </Link>
          </div>
        </div>
      </div>
    );
  }

  return (
    <div className="mx-auto max-w-7xl px-4 py-10 sm:px-6 lg:px-8">
      {/* Top Header & Navigation */}
      <div className="mb-8 flex flex-wrap items-center justify-between gap-4 border-b border-border pb-5">
        <div>
          <Link
            href={`/${locale}/products`}
            className="inline-flex items-center gap-1.5 text-xs font-semibold text-muted-foreground hover:text-foreground transition"
          >
            <ArrowLeft className="h-3.5 w-3.5" />
            {isRu ? "Вернуться в каталог" : "Back to Catalog"}
          </Link>
          <div className="mt-2 flex flex-wrap items-center gap-3">
            <h1 className="text-2xl font-extrabold tracking-tight text-foreground sm:text-3xl">
              {isRu ? "Заказ" : "Order"} #{order.id.slice(0, 8)}
            </h1>

            <span
              className={`inline-flex items-center gap-1.5 rounded-full px-3 py-1 text-xs font-bold ${
                isCancelled
                  ? "bg-destructive/10 text-destructive"
                  : status === "DELIVERED"
                  ? "bg-emerald-500/10 text-emerald-600 dark:text-emerald-400"
                  : "bg-primary/10 text-primary"
              }`}
            >
              {isCancelled ? (
                <>
                  <XCircle className="h-3.5 w-3.5" />
                  {isRu ? "Отменен" : "Cancelled"}
                </>
              ) : status === "DELIVERED" ? (
                <>
                  <CheckCircle2 className="h-3.5 w-3.5" />
                  {isRu ? "Доставлен" : "Delivered"}
                </>
              ) : (
                <>
                  <Clock className="h-3.5 w-3.5" />
                  {({
                    PENDING: isRu ? "Ожидает подтверждения" : "Awaiting confirmation",
                    CONFIRMED: isRu ? "Подтверждён" : "Confirmed",
                    PAID: isRu ? "Оплачен" : "Paid",
                    SHIPPED: isRu ? "Отправлен" : "Shipped",
                  } as Record<string, string>)[status ?? ""] ?? (isRu ? "Статус не подтверждён" : "Status not confirmed")}
                </>
              )}
            </span>
          </div>
        </div>

        <div className="flex items-center gap-2">
          <button
            type="button"
            onClick={handlePrint}
            className="inline-flex h-9 items-center justify-center gap-2 rounded-xl border border-border bg-card px-3 text-xs font-semibold text-foreground hover:bg-muted transition cursor-pointer"
          >
            <Printer className="h-3.5 w-3.5" />
            <span>{isRu ? "Печать заказа" : "Print order"}</span>
          </button>
        </div>
      </div>

      {/* Main Grid: Status Tracker & Content */}
      <div className="space-y-8">
        {(events.length > 0 || trackingNumber) && (
          <section className="rounded-3xl border border-border bg-card p-5 shadow-xs sm:p-8">
            <div className="mb-5 flex flex-wrap items-center justify-between gap-3">
              <h2 className="text-base font-bold text-foreground">{isRu ? "События заказа" : "Order events"}</h2>
              {trackingNumber && (
                <div className="flex min-w-0 items-center gap-2 text-xs">
                  <span className="break-all font-mono font-semibold text-foreground">{trackingNumber}</span>
                  <button type="button" onClick={() => void handleCopyTracking(trackingNumber)}
                    className="shrink-0 rounded p-2 text-muted-foreground hover:text-foreground"
                    aria-label={isRu ? "Скопировать трек-номер" : "Copy tracking number"}>
                    <Copy aria-hidden="true" className="size-4" />
                  </button>
                  {copiedTracking && <span role="status">{isRu ? "Скопировано" : "Copied"}</span>}
                </div>
              )}
            </div>
            <ol className="grid gap-3 sm:grid-cols-2 lg:grid-cols-3">
              {events.map((event) => (
                <li key={event.key} className="rounded-xl border border-border p-3">
                  <h3 className="text-sm font-semibold">{event.title}</h3>
                  <time dateTime={event.date ?? undefined} className="mt-1 block text-xs text-muted-foreground">
                    {event.date ? new Date(event.date).toLocaleString(locale, {
                      dateStyle: "medium", timeStyle: "short",
                    }) : null}
                  </time>
                </li>
              ))}
            </ol>
          </section>
        )}

        <div className="grid grid-cols-1 gap-8 lg:grid-cols-12">
          {/* Left Column: Items & Customer Details (8 cols) */}
          <div className="space-y-6 lg:col-span-7 xl:col-span-8">
            {/* Items List */}
            <div className="rounded-3xl border border-border bg-card p-6 shadow-xs">
              <h3 className="text-base font-bold text-foreground pb-4 border-b border-border/80 flex items-center justify-between">
                <span>{isRu ? "Состав заказа" : "Ordered Items"}</span>
                <span className="text-xs font-normal text-muted-foreground">
                  {order.lineItems.length}{" "}
                  {isRu ? "поз." : "items"}
                </span>
              </h3>

              <div className="divide-y divide-border/60">
                {order.lineItems.map((item) => (
                  <div
                    key={item.id}
                    className="py-4 flex flex-col sm:flex-row items-start sm:items-center justify-between gap-4"
                  >
                    <div className="flex items-center gap-3">
                      <div className="flex h-12 w-12 shrink-0 items-center justify-center rounded-xl bg-muted text-muted-foreground">
                        <Package className="h-6 w-6" />
                      </div>
                      <div>
                        <h4 className="text-sm font-semibold text-foreground">
                          {item.title}
                        </h4>
                        <div className="mt-0.5 flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
                          {item.sku && (
                            <span>
                              {isRu ? "Арт:" : "SKU:"} {item.sku}
                            </span>
                          )}
                          <span>•</span>
                          <span>
                            {item.quantity} x{" "}
                            {item.unitPrice}{" "}
                            {item.currencyCode || currencyCode}
                          </span>
                        </div>
                      </div>
                    </div>

                    <div className="text-right sm:text-right w-full sm:w-auto">
                      <span className="text-sm font-bold text-foreground">
                        {item.totalPrice}{" "}
                        {item.currencyCode || currencyCode}
                      </span>
                    </div>
                  </div>
                ))}
              </div>
            </div>

            {/* Delivery & Shipping Info Card */}
            <div className="grid grid-cols-1 gap-6 sm:grid-cols-2">
              <div className="rounded-3xl border border-border bg-card p-6 shadow-xs">
                <div className="flex items-center gap-2 text-primary pb-3 border-b border-border/60">
                  <MapPin className="h-4 w-4" />
                  <h3 className="text-xs font-bold uppercase tracking-wider text-foreground">
                    {isRu ? "Адрес доставки" : "Delivery Address"}
                  </h3>
                </div>

                <div className="mt-4 space-y-1 text-sm text-foreground">
                  <span className="font-semibold block">{customerName}</span>
                  {customerPhone && (
                    <span className="text-xs text-muted-foreground block">
                      {customerPhone}
                    </span>
                  )}
                  {customerEmail && (
                    <span className="text-xs text-muted-foreground block">
                      {customerEmail}
                    </span>
                  )}
                  <p className="mt-2 text-xs text-muted-foreground leading-relaxed">
                    {shippingCity}
                    {shippingStreet ? `, ${shippingStreet}` : ""}
                    {shippingPostal ? `, ${shippingPostal}` : ""}
                    {shippingCountry ? ` (${shippingCountry})` : ""}
                  </p>
                </div>
              </div>

              {/* Shipping Method & Carrier */}
              <div className="rounded-3xl border border-border bg-card p-6 shadow-xs">
                <div className="flex items-center gap-2 text-primary pb-3 border-b border-border/60">
                  <Truck className="h-4 w-4" />
                  <h3 className="text-xs font-bold uppercase tracking-wider text-foreground">
                    {isRu ? "Служба доставки" : "Fulfillment & Courier"}
                  </h3>
                </div>

                <div className="mt-4 space-y-2 text-sm">
                  {carrier && (
                    <div>
                      <span className="text-xs text-muted-foreground block">{isRu ? "Перевозчик" : "Carrier"}</span>
                      <span className="font-semibold text-foreground">{carrier}</span>
                    </div>
                  )}
                  {trackingNumber ? (
                    <div>
                      <span className="text-xs text-muted-foreground block">{isRu ? "Трек-номер отправления" : "Tracking number"}</span>
                      <span className="break-all font-mono text-xs font-bold text-primary">{trackingNumber}</span>
                    </div>
                  ) : (
                    <p className="text-xs text-muted-foreground">{isRu ? "Трек-номер не предоставлен." : "No tracking number provided."}</p>
                  )}
                </div>
              </div>
            </div>
          </div>

          {/* Right Column: Payment & Price Summary (4 cols) */}
          <div className="space-y-6 lg:col-span-5 xl:col-span-4">
            {/* Price Breakdown Card */}
            <div className="rounded-3xl border border-border bg-card p-6 shadow-xs">
              <h3 className="text-base font-bold text-foreground pb-4 border-b border-border/80">
                {isRu ? "Суммы заказа" : "Order amounts"}
              </h3>

              <div className="mt-4 space-y-2.5 text-xs">
                <div className="flex justify-between text-muted-foreground">
                  <span>{isRu ? "Товары" : "Subtotal"}</span>
                  <span className="font-medium text-foreground">
                    {order.subtotalAmount} {currencyCode}
                  </span>
                </div>

                {hasPositiveAmount(order.adjustmentTotal) && (
                  <div className="flex justify-between text-destructive">
                    <span>{isRu ? "Скидка" : "Discount"}</span>
                    <span className="font-semibold">
                      -{order.adjustmentTotal} {currencyCode}
                    </span>
                  </div>
                )}

                <div className="flex justify-between text-muted-foreground">
                  <span>{isRu ? "Доставка" : "Shipping"}</span>
                  <span className="font-medium text-foreground">
                    {order.shippingTotal} {currencyCode}
                  </span>
                </div>

                {hasPositiveAmount(order.taxTotal) && (
                  <div className="flex justify-between text-muted-foreground">
                    <span>{isRu ? "НДС / Налог" : "Tax"}</span>
                    <span className="font-medium text-foreground">
                      {order.taxTotal} {currencyCode}
                    </span>
                  </div>
                )}

                <div className="flex justify-between border-t border-border pt-3 text-sm font-extrabold text-foreground">
                  <span>{isRu ? "Сумма заказа" : "Total Amount"}</span>
                  <span className="text-lg text-primary">
                    {order.totalAmount} {currencyCode}
                  </span>
                </div>
              </div>

              {paymentMethodLabel && (
                <div className="mt-6 flex items-center gap-2 rounded-xl border border-border bg-background p-3 text-xs font-semibold">
                  <CreditCard aria-hidden="true" className="size-4 text-primary" />
                  <span>{paymentMethodLabel}</span>
                </div>
              )}
            </div>
          </div>
        </div>
      </div>
    </div>
  );
}
