import assert from "node:assert/strict";
import test from "node:test";
import { cleanStorefrontHref, storefrontLanguageHref } from "./public-path.ts";

test("shopper navigation strips only its own locale and preserves query and fragment", () => {
  assert.equal(cleanStorefrontHref("/ru/products?currency=USD#specs", "ru"), "/products?currency=USD#specs");
  assert.equal(cleanStorefrontHref("/ru", "ru"), "/");
  assert.equal(cleanStorefrontHref("/fr/products", "ru"), "/fr/products");
  assert.equal(cleanStorefrontHref("/ru/shop?storefront_language=1", "ru"), "/ru/shop?storefront_language=1");
  assert.equal(cleanStorefrontHref("/ru//foreign.invalid", "ru"), "/ru//foreign.invalid");
  assert.equal(cleanStorefrontHref("/ru/..//foreign.invalid", "ru"), "/ru/..//foreign.invalid");
  assert.equal(cleanStorefrontHref("https://elsewhere.invalid/ru/shop", "ru"), "https://elsewhere.invalid/ru/shop");
  assert.equal(storefrontLanguageHref("/fr/boutique"), "/fr/boutique?storefront_language=1");
});
