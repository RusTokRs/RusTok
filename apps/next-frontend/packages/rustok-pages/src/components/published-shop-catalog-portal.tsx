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

import { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { registerLandingOwnerSurfaces } from "./landing-bridge";
import {
  SHOP_CATALOG_ATTRIBUTE, SHOP_CATALOG_CATEGORY_ATTRIBUTE, SHOP_CATALOG_MARKERS, readShopArrival,
  type PublishedShopCatalogSlots, type ShopArrival,
} from "./shop-catalog-slots";

const LANDING_BODY = '.fly-page-body[data-fly-page-body="true"]';
const SELECTOR = `div[${SHOP_CATALOG_ATTRIBUTE}]`;
type Targets = Partial<Record<keyof typeof SHOP_CATALOG_MARKERS, HTMLDivElement>> & {
  newProducts?: { node: HTMLDivElement; arrival: ShopArrival };
};

function firstEmptyTargets(body: HTMLDivElement): Targets {
  const targets: Targets = {};
  for (const node of body.querySelectorAll(SELECTOR)) {
    if (!(node instanceof HTMLDivElement) || node.closest("[data-fly-page-body]") !== body ||
        body.contains(node.closest("[data-rustok-page-builder-storefront]")) ||
        node.childElementCount !== 0 || node.textContent?.trim()) continue;
    const marker = node.getAttribute(SHOP_CATALOG_ATTRIBUTE);
    switch (marker) {
      case SHOP_CATALOG_MARKERS.combined: targets.combined ??= node; break;
      case SHOP_CATALOG_MARKERS.categories: targets.categories ??= node; break;
      default: {
        const arrival = readShopArrival(marker, node.getAttribute(SHOP_CATALOG_CATEGORY_ATTRIBUTE));
        if (arrival) targets.newProducts ??= { node, arrival };
      }
    }
  }
  return targets;
}

export function PublishedShopCatalogPortal({ locale, allowCombined, categories, newProducts, arrival }: PublishedShopCatalogSlots) {
  const anchor = useRef<HTMLSpanElement>(null);
  const [targets, setTargets] = useState<Targets>({});

  useEffect(() => {
    // The host body immediately precedes this anchor. Authored IDs or
    // matches in another landing cannot redirect the portals.
    const body = anchor.current?.previousElementSibling;
    if (!(body instanceof HTMLDivElement) || !body.matches(LANDING_BODY)) return;
    let releaseOwnerSurfaces: (() => void) | undefined;
    const frame = window.requestAnimationFrame(() => {
      if (anchor.current?.previousElementSibling === body && body.isConnected) {
        const admitted = firstEmptyTargets(body);
        releaseOwnerSurfaces = registerLandingOwnerSurfaces([
          admitted.categories, admitted.combined, admitted.newProducts?.node,
        ]);
        setTargets(admitted);
      }
    });
    // The artifact-hash key unmounts React's portal nodes on replacement.
    return () => {
      window.cancelAnimationFrame(frame);
      releaseOwnerSurfaces?.();
    };
  }, []);

  const arrivals = targets.newProducts;
  const dedicated = Boolean(targets.categories || arrivals);
  return (
    <>
      <span ref={anchor} hidden aria-hidden="true" />
      {dedicated ? (
        <>
          {targets.categories && categories
            ? createPortal(<div lang={locale}>{categories}</div>, targets.categories)
            : null}
          {arrivals && newProducts && arrival?.count === arrivals.arrival.count && arrival?.categoryId === arrivals.arrival.categoryId
            ? createPortal(<div lang={locale}>{newProducts}</div>, arrivals.node)
            : null}
        </>
      ) : allowCombined && targets.combined ? (
        createPortal(<div lang={locale} className="space-y-8 border-t border-border pt-6">{categories}{newProducts}</div>, targets.combined)
      ) : null}
    </>
  );
}
