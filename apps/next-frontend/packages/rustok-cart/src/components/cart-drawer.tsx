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

import { useEffect, useId, useRef } from "react";
import Link from "@/shared/locale/shopper-navigation";
import { useTranslations } from "@rustok/next-fluent";
import { ArrowRight, Loader2, Minus, Package, Plus, ShoppingBag, Trash2, X } from "lucide-react";
import { useCart } from "../context/cart-context";
import { checkoutCartHref } from "../core";

interface CartDrawerProps {
  locale?: string;
  catalogHref?: string;
  checkoutEnabled?: boolean;
}

// Cart returns decimal strings. Don't round them or turn a missing/invalid number into zero.
function hasPositiveAmount(amount: string) {
  return /^\d+(?:\.\d+)?$/.test(amount) && /[1-9]/.test(amount);
}

const actionClass =
  "inline-flex size-10 shrink-0 items-center justify-center rounded-lg text-muted-foreground hover:bg-accent hover:text-foreground focus-visible:outline-2 focus-visible:outline-ring disabled:opacity-50";

export function CartDrawer({ locale = "ru", catalogHref, checkoutEnabled = false }: CartDrawerProps) {
  const {
    cart, isOpen, isLoading, isUpdating, enabled, itemCount, reference, actionError,
    closeCart, updateQuantity, removeItem, refreshCart, clearCart,
  } = useCart();
  const t = useTranslations("Cart");
  const titleId = useId();
  const drawerRef = useRef<HTMLDialogElement>(null);
  const uncertain = !enabled || actionError === "auth" || actionError === "restore" || actionError === "unconfirmed";
  const pending = isLoading || isUpdating;
  const lines = cart?.lineItems ?? [];
  const checkoutHref = checkoutEnabled && !pending && !uncertain && cart
    ? checkoutCartHref(locale, cart)
    : null;
  const deliveryGroups = cart?.deliveryGroups ?? [];
  const shippingSelected = deliveryGroups.length > 0 &&
    deliveryGroups.every((group) => group.selectedShippingOptionId);

  useEffect(() => {
    const dialog = drawerRef.current;
    if (!dialog || !isOpen) return;
    if (!dialog.open) dialog.showModal();
    const body = document.body;
    const shouldUnlock = !body.classList.contains("overflow-hidden");
    if (shouldUnlock) body.classList.add("overflow-hidden");
    return () => {
      if (dialog.open) dialog.close();
      if (shouldUnlock) body.classList.remove("overflow-hidden");
    };
  }, [isOpen]);

  return (
    <dialog
      ref={drawerRef}
      aria-labelledby={titleId}
      onCancel={(event) => {
        event.preventDefault();
        closeCart();
      }}
      onClick={(event) => {
        if (event.target === event.currentTarget) closeCart();
      }}
      className="fixed inset-y-0 right-0 left-auto rtl:right-auto rtl:left-0 m-0 h-dvh max-h-none w-full max-w-md border-0 border-s border-solid border-border bg-card p-0 text-foreground shadow-2xl backdrop:bg-black/60"
    >
      {isOpen && (
        <div className="flex h-full min-h-0 flex-col">
          <header className="flex shrink-0 items-center justify-between gap-4 border-b border-border px-4 py-3 sm:px-6">
            <div className="flex min-w-0 items-center gap-3">
              <span className="flex size-10 shrink-0 items-center justify-center rounded-lg bg-primary/10 text-primary">
                <ShoppingBag aria-hidden="true" className="size-5" />
              </span>
              <div className="min-w-0">
                <h2 id={titleId} className="text-lg font-semibold">{t("title")}</h2>
                <p className="text-xs text-muted-foreground">
                  {uncertain
                    ? t("stateUnknown")
                    : pending ? t("loading") : cart
                      ? (itemCount > 0 ? t("itemsCount", { count: itemCount }) : t("currentlyEmpty"))
                      : t("noReference")}
                </p>
              </div>
            </div>
            <button type="button" onClick={closeCart} className={actionClass} aria-label={t("close")}>
              <X aria-hidden="true" className="size-5" />
            </button>
          </header>

          <div className="min-h-0 flex-1 overflow-y-auto overscroll-contain px-4 py-5 sm:px-6" aria-busy={pending}>
            {uncertain ? (
              <div className="space-y-3 rounded-lg border border-destructive p-4 text-sm">
                <p role="alert">
                  {t(!enabled ? "disabledError" : actionError === "auth" ? "authError" :
                    actionError === "restore" ? "restoreError" : "unconfirmedError")}
                </p>
                {enabled && reference && actionError !== "auth" && (
                  <button type="button" disabled={isUpdating} onClick={() => void refreshCart()}
                    className="rounded-lg border border-border px-3 py-2 disabled:opacity-50">
                    {t("inspect")}
                  </button>
                )}
                {enabled && ((!!reference && actionError === "restore") || actionError === "unconfirmed") && (
                  <>
                    <p className="text-xs text-muted-foreground">{t("forgetWarning")}</p>
                    <button type="button" disabled={isUpdating} onClick={clearCart}
                      className="rounded-lg border border-border px-3 py-2 disabled:opacity-50">
                      {t("forgetReference")}
                    </button>
                  </>
                )}
              </div>
            ) : pending ? (
              <div role="status" className="grid min-h-40 place-content-center justify-items-center gap-3 text-sm text-muted-foreground">
                <Loader2 aria-hidden="true" className="size-7 animate-spin text-primary" />
                <p>{t("loading")}</p>
              </div>
            ) : lines.length === 0 ? (
              <div className="grid min-h-56 place-content-center justify-items-center gap-3 text-center">
                <ShoppingBag aria-hidden="true" className="size-10 text-muted-foreground" />
                <h3 className="font-semibold">{t(cart ? "empty" : "noReference")}</h3>
                <p className="max-w-64 text-sm text-muted-foreground">{t("emptySubtitle")}</p>
                {catalogHref ? (
                  <Link href={catalogHref} onClick={closeCart}
                    className="inline-flex min-h-10 items-center gap-2 rounded-lg bg-primary px-4 text-sm font-semibold text-primary-foreground hover:bg-primary/90">
                    {t("browseCatalog")}
                    <ArrowRight aria-hidden="true" className="size-4 rtl:rotate-180" />
                  </Link>
                ) : (
                  <button type="button" onClick={closeCart}
                    className="min-h-10 rounded-lg border border-border px-4 text-sm font-semibold hover:bg-accent">
                    {t("continueShopping")}
                  </button>
                )}
              </div>
            ) : (
              <ul className="space-y-3">
                {lines.map((item) => (
                  <li key={item.id} className="flex items-start gap-3 rounded-xl border border-border bg-background p-3">
                    <span className="flex size-12 shrink-0 items-center justify-center rounded-lg bg-muted/60 text-muted-foreground">
                      <Package aria-hidden="true" className="size-6" />
                    </span>
                    <div className="min-w-0 flex-1 space-y-2">
                      <div className="flex items-start justify-between gap-1">
                        <div className="min-w-0">
                          <h3 className="break-words text-sm font-semibold">{item.title}</h3>
                          {item.sku && <p className="break-all text-xs text-muted-foreground">SKU: {item.sku}</p>}
                          <p className="text-xs text-muted-foreground">{t("unitPrice")}: {item.unitPrice} {item.currencyCode}</p>
                        </div>
                        <button type="button" onClick={() => void removeItem(item.id)}
                          className={`${actionClass} hover:text-destructive`} aria-label={`${t("remove")}: ${item.title}`}>
                          <Trash2 aria-hidden="true" className="size-4" />
                        </button>
                      </div>
                      <div className="flex flex-wrap items-center justify-between gap-2">
                        <div className="inline-flex items-center rounded-lg border border-border" role="group" aria-label={`${t("quantity")}: ${item.title}`}>
                          <button type="button" disabled={item.quantity <= 1}
                            onClick={() => void updateQuantity(item.id, item.quantity - 1)}
                            className={actionClass} aria-label={t("decrease")}>
                            <Minus aria-hidden="true" className="size-4" />
                          </button>
                          <span className="min-w-7 px-1 text-center text-sm font-semibold tabular-nums">{item.quantity}</span>
                          <button type="button" disabled={item.quantity >= 2_147_483_647}
                            onClick={() => void updateQuantity(item.id, item.quantity + 1)}
                            className={actionClass} aria-label={t("increase")}>
                            <Plus aria-hidden="true" className="size-4" />
                          </button>
                        </div>
                        <span className="break-all text-sm font-semibold tabular-nums">{item.totalPrice} {item.currencyCode}</span>
                      </div>
                    </div>
                  </li>
                ))}
              </ul>
            )}
          </div>

          {!pending && !uncertain && lines.length > 0 && cart && (
            <footer className="shrink-0 space-y-3 border-t border-border bg-card px-4 py-4 sm:px-6">
              <dl className="space-y-2 text-sm tabular-nums">
                <div className="flex justify-between gap-3">
                  <dt>{t("subtotal")}</dt>
                  <dd className="break-all text-end">{cart.subtotalAmount} {cart.currencyCode}</dd>
                </div>
                {hasPositiveAmount(cart.adjustmentTotal) && (
                  <div className="flex justify-between gap-3 text-destructive">
                    <dt>{t("discount")}</dt>
                    <dd className="break-all text-end">−{cart.adjustmentTotal} {cart.currencyCode}</dd>
                  </div>
                )}
                <div className="flex justify-between gap-3 text-muted-foreground">
                  <dt>{t("shipping")}</dt>
                  <dd className="text-end">
                    {hasPositiveAmount(cart.shippingTotal) || shippingSelected
                      ? `${cart.shippingTotal} ${cart.currencyCode}`
                      : t("calculatedAtCheckout")}
                  </dd>
                </div>
                <div className="flex justify-between gap-3 border-t border-border pt-2 font-semibold">
                  <dt>{t("total")}</dt>
                  <dd className="break-all text-end">{cart.totalAmount} {cart.currencyCode}</dd>
                </div>
              </dl>
              {checkoutHref && (
                <Link href={checkoutHref} onClick={closeCart}
                  className="flex min-h-11 items-center justify-center gap-2 rounded-lg bg-primary px-4 text-sm font-semibold text-primary-foreground hover:bg-primary/90">
                  {t("proceedToCheckout")}
                  <ArrowRight aria-hidden="true" className="size-4 rtl:rotate-180" />
                </Link>
              )}
              <button type="button" className="min-h-9 w-full rounded-lg text-sm text-muted-foreground hover:bg-accent"
                onClick={closeCart}>
                {t("continueShopping")}
              </button>
            </footer>
          )}
        </div>
      )}
    </dialog>
  );
}
