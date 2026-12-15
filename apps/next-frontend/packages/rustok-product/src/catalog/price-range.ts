/*
 * Copyright (c) 2026 RusTokRs.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 */

export interface CatalogPriceRange {
  minPrice?: string;
  maxPrice?: string;
}

export function parseCatalogPriceRange(
  min: unknown, max: unknown, currency: unknown,
): { kind: "none" } | { kind: "invalid" } | { kind: "active"; range: CatalogPriceRange } {
  if (min === undefined && max === undefined) return { kind: "none" };
  const valid = (value: unknown): value is string =>
    typeof value === "string" && !/[^0-9.]/.test(value) && /^[0-9]{1,10}(?:\.[0-9]{1,6})?$/.test(value);
  if (typeof currency !== "string" || currency.length !== 3 || !/^[A-Za-z]{3}$/.test(currency) ||
      (min !== undefined && !valid(min)) || (max !== undefined && !valid(max))) {
    return { kind: "invalid" };
  }
  const minPrice = typeof min === "string" ? min : undefined;
  const maxPrice = typeof max === "string" ? max : undefined;
  const scaled = (value: string) => {
    const [integer, fraction = ""] = value.split(".");
    return integer.padStart(10, "0") + fraction.padEnd(6, "0");
  };
  if (minPrice !== undefined && maxPrice !== undefined && scaled(minPrice) > scaled(maxPrice)) {
    return { kind: "invalid" };
  }
  return { kind: "active", range: { minPrice, maxPrice } };
}
