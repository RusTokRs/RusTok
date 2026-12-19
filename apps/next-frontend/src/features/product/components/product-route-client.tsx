/*
 * Copyright (c) 2026 RusTokRs.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 */
"use client";

import {
  ProductDetailView,
  type ProductDetailViewProps,
} from "@rustok/product-frontend/detail-view";
import { useCallback, type ReactNode } from "react";
import {
  RecommendationCurrencyProvider,
  recommendationCurrencyVisit,
  useRecommendationCurrency,
} from "@rustok/product-relations-frontend/client";
import { useStorefrontAuth } from "@/shared/lib/auth-session";
import { storefrontGraphql } from "@/shared/lib/graphql";

/** Keep the executor on the client side of the RSC boundary. */
export function ProductRouteClient(
  { recommendations, ...props }:
    Omit<ProductDetailViewProps, "graphql" | "token" | "onExplicitCurrencyChange"> &
    { recommendations?: ReactNode },
) {
  const auth = useStorefrontAuth();
  const [currencyVisit, setCurrencyVisit] = useRecommendationCurrency();
  const selectCurrency = useCallback((currencyCode: string | null) => {
    setCurrencyVisit(recommendationCurrencyVisit(currencyCode));
  }, [setCurrencyVisit]);
  return (
    <RecommendationCurrencyProvider value={currencyVisit}>
      <ProductDetailView
        {...props}
        token={auth.token}
        graphql={storefrontGraphql}
        onExplicitCurrencyChange={selectCurrency}
      />
      {recommendations}
    </RecommendationCurrencyProvider>
  );
}
