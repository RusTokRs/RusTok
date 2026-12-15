/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

import { parsePricingUuid } from "@rustok/pricing-frontend/core";

/** Resolve only the supplied canonical Product route and an explicit allowlist. */
export function productShareUrl(
  origin: string,
  path: string,
  productId: string,
  variantId?: string,
): string {
  if (!path.startsWith("/") || path.startsWith("//") || path.includes("\\") || /[\r\n\t]/.test(path)) {
    throw new Error("Product route is not root-relative");
  }
  const target = new URL(path, origin);
  if (target.origin !== origin || (target.protocol !== "https:" && target.protocol !== "http:")) {
    throw new Error("Product route is not same-origin");
  }
  const params = new URLSearchParams({ product_id: parsePricingUuid(productId) });
  if (variantId) {
    try {
      params.set("variant_id", parsePricingUuid(variantId));
    } catch {
      // An invalid optional SKU is not a shareable selection.
    }
  }
  target.search = params.toString();
  target.hash = "";
  return target.href;
}
