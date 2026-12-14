/*
 * Copyright (c) 2026 RusTokRs.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 */

"use client";

import { createContext, useContext, useEffect, useInsertionEffect, useMemo, useRef, useState } from "react";
import { ProductCardView } from "@rustok/product-frontend/card-view";
import {
  loadRecommendations,
  type Recommendations,
  type RelatedProduct,
} from "./recommendations";

type CardLabels = Parameters<typeof ProductCardView>[0]["labels"];

import { quotesAreCurrent, type CurrencyVisit } from "./currency";
export { recommendationCurrencyVisit } from "./currency";
const CurrencyContext = createContext<CurrencyVisit | null>(null);

// Deliberate buyer selections only: the buyer also writes implicit Pricing
// defaults and Cart recovery context into the same browser URL.
export function useRecommendationCurrency() {
  return useState<CurrencyVisit | null>(null);
}
export const RecommendationCurrencyProvider = CurrencyContext.Provider;

function RecommendationRail({ id, title, items, locale, currencyCode, labels, quotesVisible }: {
  id: string;
  title: string;
  items: RelatedProduct[];
  locale: string;
  currencyCode?: string;
  labels: CardLabels;
  quotesVisible: boolean;
}) {
  if (!Array.isArray(items) || items.length === 0) return null;
  return (
    <section aria-labelledby={id} className="space-y-4 border-t border-border pt-6">
      <h2 id={id} className="text-xl font-semibold text-foreground">{title}</h2>
      <ul className="grid list-none grid-cols-2 gap-3 sm:grid-cols-3 sm:gap-4 xl:grid-cols-4">
        {items.map(({ id, title, handle, image, priceFrom }) => {
          // This projection owns an effective quote, not a fallback to buyer
          // pricing or an advertised list amount in another currency.
          const price =
            quotesVisible && currencyCode && priceFrom?.currencyCode === currencyCode &&
            typeof priceFrom.amount === "string" && priceFrom.amount.trim()
              ? priceFrom
              : null;
          return (
            <li key={id} className="min-w-0">
              <ProductCardView
                product={{ id, title, handle, primaryImage: image, priceFrom: price }}
                locale={locale}
                currencyCode={currencyCode ?? undefined}
                showPrice={price !== null}
                labels={labels}
              />
            </li>
          );
        })}
      </ul>
    </section>
  );
}

export function RecommendationRails({
  seed, initialCurrency, tenantSlug, productId, locale, labels, titles,
}: {
  seed: Recommendations;
  initialCurrency?: string;
  tenantSlug: string;
  productId: string;
  locale: string;
  labels: CardLabels;
  titles: { related: string; accessories: string };
}) {
  const visit = useContext(CurrencyContext);
  const scope = useMemo(() => ({ tenantSlug, productId, locale }), [tenantSlug, productId, locale]);
  const attempt = useMemo(() => visit && { scope, visit }, [scope, visit]);
  const committed = useRef<typeof attempt>(null);
  useInsertionEffect(() => {
    committed.current = attempt;
    return () => { if (committed.current === attempt) committed.current = null; };
  }, [attempt]);
  const [resolved, setResolved] = useState<{
    scope: typeof scope;
    visit: CurrencyVisit;
    recommendations: Recommendations;
  } | null>(null);
  useEffect(() => {
    if (!attempt) return;
    let isCurrent = true;
    const { scope, visit } = attempt;
    void loadRecommendations(scope.tenantSlug, scope.productId, scope.locale, visit.code)
      .then((result) => {
        if (isCurrent && committed.current === attempt) {
          setResolved({
            scope,
            visit,
            recommendations: result.enabled
              ? result.recommendations
              : { related: [], accessories: [] },
          });
        }
      })
      .catch(() => {
        // Keep the cards, but never revive a quote after a failed refresh.
      });
    return () => { isCurrent = false; };
  }, [attempt]);

  const scoped = resolved?.scope === scope ? resolved : null;
  const recommendations = scoped?.recommendations ?? seed;
  if (!recommendations.accessories.length && !recommendations.related.length) return null;
  const currencyCode = visit ? visit.code : initialCurrency;
  // Each deliberate choice has a distinct identity, including A → B → A.
  const quotesVisible = quotesAreCurrent(visit, scoped?.visit);
  return (
    <div className="space-y-6">
      <RecommendationRail id="product-accessories-title" title={titles.accessories}
        items={recommendations.accessories} locale={locale} currencyCode={currencyCode}
        labels={labels} quotesVisible={quotesVisible} />
      <RecommendationRail id="related-products-title" title={titles.related}
        items={recommendations.related} locale={locale} currencyCode={currencyCode}
        labels={labels} quotesVisible={quotesVisible} />
    </div>
  );
}
