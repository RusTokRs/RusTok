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

import { useEffect, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";

const CATALOG_SLOT = 'div[data-rustok-shop-catalog="v1"]';
const LANDING_BODY = '.fly-page-body[data-fly-page-body="true"]';

export function PublishedShopCatalogPortal({ locale, children }: { locale: string; children: ReactNode }) {
  const anchor = useRef<HTMLSpanElement>(null);
  const [target, setTarget] = useState<HTMLDivElement | null>(null);

  useEffect(() => {
    // The anchor comes directly after the host-owned body. Authored IDs cannot
    // change the lookup or send it into another artifact or host element.
    const body = anchor.current?.previousElementSibling;
    if (!(body instanceof HTMLDivElement) || !body.matches(LANDING_BODY)) return;
    const slot = Array.from(body.querySelectorAll(CATALOG_SLOT)).find(
      (node): node is HTMLDivElement =>
        node instanceof HTMLDivElement && node.closest(LANDING_BODY) === body
        && node.childElementCount === 0 && !node.textContent?.trim(),
    );
    if (!slot) return;

    const frame = window.requestAnimationFrame(() => {
      if (anchor.current?.previousElementSibling === body && slot.isConnected && body.contains(slot)
          && slot.matches(CATALOG_SLOT) && slot.childElementCount === 0 && !slot.textContent?.trim()) {
        setTarget(slot);
      }
    });
    // React removes only the portal's own nodes on artifact replacement/unmount.
    return () => window.cancelAnimationFrame(frame);
  }, []);

  return (
    <>
      <span ref={anchor} hidden aria-hidden="true" />
      {target ? createPortal(<div lang={locale}>{children}</div>, target) : null}
    </>
  );
}
