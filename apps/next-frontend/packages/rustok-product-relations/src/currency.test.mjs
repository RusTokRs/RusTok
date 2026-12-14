/*
 * Copyright (c) 2026 RusTokRs.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 */

import assert from "node:assert/strict";
import test from "node:test";
import {
  normalizeRecommendationCurrency,
  quotesAreCurrent,
  recommendationCurrencyVisit,
} from "./currency.ts";

test("only one validated route currency or a direct buyer choice can ask for a quote", () => {
  assert.equal(normalizeRecommendationCurrency(undefined), undefined);
  assert.equal(normalizeRecommendationCurrency(["USD", "EUR"]), undefined);
  assert.equal(recommendationCurrencyVisit(null).code, undefined);
  assert.equal(recommendationCurrencyVisit(" usd ").code, "USD");
});

test("returning to the initial currency does not revive its earlier observation", () => {
  const initial = recommendationCurrencyVisit("USD");
  const different = recommendationCurrencyVisit("EUR");
  const revisited = recommendationCurrencyVisit("USD");
  assert.equal(quotesAreCurrent(null, undefined), true);
  assert.equal(quotesAreCurrent(initial, undefined), false);
  assert.equal(quotesAreCurrent(different, initial), false);
  assert.equal(quotesAreCurrent(revisited, initial), false);
  assert.equal(quotesAreCurrent(revisited, revisited), true);
});
