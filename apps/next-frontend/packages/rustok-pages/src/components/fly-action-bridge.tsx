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

// Byte-exact copy of the canonical Rust asset; its document listener is idempotent.
import "./fly-actions.js";

import { useLayoutEffect, useRef, useState } from "react";
import { useStorefrontRouter as useRouter } from "@/shared/locale/shopper-navigation";
import { useParams } from "next/navigation";
import { useTranslations } from "@rustok/next-fluent";
import { useCart } from "@rustok/cart-frontend";
import { useStorefrontModuleEnabled } from "@/shared/lib/enabled-modules-context";
import {
  installLandingBridge,
  LANDING_CONTROL_SELECTOR,
  syncLandingCommerceActions,
  type LandingBridgeError,
} from "./landing-bridge";

export type { FlyActionDetail } from "./landing-bridge";

export function FlyActionBridge() {
  const router = useRouter();
  const { locale } = useParams<{ locale: string }>();
  const cart = useCart();
  const productEnabled = useStorefrontModuleEnabled("product");
  const messages = useTranslations("PageBuilder");
  const [error, setError] = useState<LandingBridgeError | null>(null);
  const marker = useRef<HTMLSpanElement>(null);
  const errorDisabled = (error === "buyer_handoff_invalid" && (!productEnabled || !cart.enabled))
    || ((error === "catalog_handoff_invalid" || error === "product_handoff_invalid") && !productEnabled)
    || (error === "cart_unavailable" && !cart.enabled);
  if (errorDisabled) {
    setError(null);
  }

  // Refresh handlers and counters before a committed capability change can be observed by
  // the browser or another host layout effect; the previous closure must not handle that scope.
  useLayoutEffect(() => {
    // The island is the landing body's sibling. Binding to that body avoids processing host
    // navigation and prevents multiple landing instances from handling the same event twice.
    const root = marker.current?.parentElement?.querySelector<HTMLElement>(":scope > .fly-page-body");
    if (!root) return;
    const uncertain = !cart.enabled || cart.actionError === "auth" ||
      cart.actionError === "restore" || cart.actionError === "unconfirmed";
    const selector = "[data-fly-island='cart_count']";
    const syncCounters = () => {
      for (const counter of root.querySelectorAll(selector)) {
        if (counter.closest("[data-fly-page-body], .fly-page-body") !== root) continue;
        const text = uncertain ? "—" : cart.isLoading || cart.isUpdating ? "…" : String(cart.itemCount);
        if (counter.textContent !== text) counter.textContent = text;
        counter.setAttribute("aria-busy", cart.isLoading || cart.isUpdating ? "true" : "false");
      }
    };
    syncCounters();
    syncLandingCommerceActions(root, productEnabled, cart.enabled);
    // HTML replacement need not remount the island. Only observe authored action attributes;
    // the bridge's own availability marker must not reschedule this observer.
    const observer = new MutationObserver((records) => {
      let countersChanged = false;
      let actionsChanged = false;
      for (const record of records) {
        if (record.type === "attributes") {
          actionsChanged = true;
          countersChanged ||= record.attributeName === "data-fly-island";
        }
        for (const node of record.addedNodes) {
          if (node.nodeType !== 1) continue;
          const element = node as Element;
          countersChanged ||= element.matches(selector) || !!element.querySelector(selector);
          actionsChanged ||= element.matches(LANDING_CONTROL_SELECTOR) || !!element.querySelector(LANDING_CONTROL_SELECTOR);
        }
      }
      if (countersChanged) syncCounters();
      if (actionsChanged) syncLandingCommerceActions(root, productEnabled, cart.enabled);
    });
    observer.observe(root, { childList: true, subtree: true, attributes: true, attributeFilter: ["data-fly-action", "data-fly-island"] });
    const runCartAction = (action: () => void) => {
      setError(null);
      action();
    };
    const removeBridge = installLandingBridge(root, {
      isProductEnabled: () => productEnabled,
      isCartEnabled: () => cart.enabled,
      openCatalog(query) {
        const path = locale ? `/${encodeURIComponent(locale)}/products` : "/products";
        const search = query.toString();
        router.push(search ? `${path}?${search}` : path);
      },
      openProduct(productId, query) {
        const base = locale ? `/${encodeURIComponent(locale)}/products` : "/products";
        // The valid UUID pins the record even if its translated handle changes.
        router.push(`${base}/${productId}?${query}`);
      },
      openCart: () => runCartAction(cart.openCart),
      closeCart: () => runCartAction(cart.closeCart),
      toggleCart: () => runCartAction(cart.toggleCart),
      reportError: setError,
      clearError: () => setError(null),
      navigate(href) {
        const url = new URL(href, window.location.href);
        if ((url.protocol === "http:" || url.protocol === "https:") && url.origin === window.location.origin) {
          router.push(`${url.pathname}${url.search}${url.hash}`);
        } else {
          window.location.assign(href);
        }
      },
    });
    return () => {
      observer.disconnect();
      removeBridge();
    };
  }, [cart, locale, productEnabled, router]);

  return (
    <>
      <span ref={marker} hidden aria-hidden="true" />
      {error && !errorDisabled && (
        <p role="alert" data-fly-bridge-error={error}>
          {messages(error === "buyer_handoff_invalid" ? "buyerHandoffError" :
            error === "catalog_handoff_invalid" ? "catalogHandoffError" :
            error === "product_handoff_invalid" ? "productHandoffError" : "cartUnavailable")}
        </p>
      )}
    </>
  );
}
