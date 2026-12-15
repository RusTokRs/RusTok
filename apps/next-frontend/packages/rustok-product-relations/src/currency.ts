/*
 * Copyright (c) 2026 RusTokRs.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 */

export function normalizeRecommendationCurrency(value: unknown): string | undefined {
  const normalized = typeof value === "string" ? value.trim().toUpperCase() : "";
  return /^[A-Z]{3}$/.test(normalized) ? normalized : undefined;
}

export type CurrencyVisit = { code: string | undefined };

export function recommendationCurrencyVisit(input: string | null): CurrencyVisit {
  return { code: normalizeRecommendationCurrency(input) };
}

export function quotesAreCurrent(
  visit: CurrencyVisit | null,
  resolvedVisit: CurrencyVisit | undefined,
): boolean {
  return visit === null || resolvedVisit === visit;
}
