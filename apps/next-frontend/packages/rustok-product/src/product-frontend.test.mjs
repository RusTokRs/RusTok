/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

import test from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { loadTypeScriptCore } from "../../../../../scripts/verify/ts-core-fixture.mjs";
import { writeWorkspacePackageResolver } from "../../../../../scripts/verify/lib/workspace-package-resolver.mjs";

const resolverDirectory = mkdtempSync(path.join(tmpdir(), "rustok-product-test-"));
try {
  for (const [id, packageName, packageRoot] of [
    ["product", "@rustok/product-frontend", new URL("../", import.meta.url)],
    ["grid", "@rustok/ui-grid", new URL("../../../../../packages/rustok-ui-grid/", import.meta.url)],
  ]) {
    const registration = writeWorkspacePackageResolver(resolverDirectory, {
      id, packageName, packageRoot: fileURLToPath(packageRoot),
    });
    await import(pathToFileURL(registration).href);
  }
} finally {
  rmSync(resolverDirectory, { recursive: true, force: true });
}

// Register the same extensionless workspace resolution that these modules receive in Next.
const {
  fetchCatalogSearchOptions,
  fetchShopCategoryOptions,
  fetchStorefrontCatalogFacets,
  fetchStorefrontProducts,
  fetchStorefrontProduct,
  fetchStorefrontProductPricing,
  loadStorefrontCatalog,
  storefrontProductHref,
  storefrontProductSubject,
} = await import("./api/products.ts");
const {
  catalogAppliedAttributesHref, catalogPageHref, catalogPageTargets, clearCatalogPriceHref, clearCatalogSearchHref, newestPublishedCatalogHref, newestPublishedCatalogSort,
  catalogPageSizeHref, catalogViewHref, normalizeCatalogSort, parseCatalogPage, parseCatalogPageSize, parseCatalogView, recoverEmptyCatalogHref,
  resetCatalogFilters, standaloneCatalogCardQuery, standaloneCatalogPageTargets, storefrontCatalogReturnHref, verifiedCatalogLastPage,
} = await import("./catalog/pagination.ts");
const {
  buildProductSpecificationLabels,
  buildProductSpecifications,
  formatSpecificationValue,
} = await import("./catalog/specifications.ts");
const { appliedCatalogAttributeChips, buildCatalogFacetCodes, serializeAttributeFilters, toggleAttributeFilter } = await import("./catalog/facets.ts");
const { productShareUrl } = await import("./catalog/share.ts");

test("catalog layout keeps discovery and page without carrying buyer state", () => {
  assert.equal(parseCatalogView("list"), "list");
  assert.equal(parseCatalogView(["list", "list"]), "grid");
  assert.equal(parseCatalogView("unexpected"), "grid");
  const state = {
    view: "invalid", search: "boots", brand_search: "Acme", min_price: "12.50", currency: "EUR",
    attribute_filters: "color=red", sort_by: "created_at", cart_id: "private", variant_id: "private",
  };
  const url = new URL(catalogViewHref("/ru/products", state, 3, "list"), "https://shop.example");
  assert.deepEqual(Object.fromEntries(url.searchParams), {
    search: "boots", brand_search: "Acme", attribute_filters: "color=red", currency: "EUR",
    min_price: "12.50", sort_by: "created_at", view: "list", page: "3",
  });
  assert.equal(new URL(catalogViewHref("/ru/products", url.searchParams, 3, "grid"), url).searchParams.has("view"), false);
  const reset = new URL(resetCatalogFilters("/ru/products", url.searchParams), url);
  assert.equal(reset.searchParams.get("view"), "list");
  assert.equal(reset.searchParams.has("min_price"), false);
  const back = new URL(storefrontCatalogReturnHref("ru", url.search), url);
  assert.equal(back.searchParams.get("view"), "list");
  assert.equal(back.searchParams.get("brand_search"), "Acme");
});

test("standalone page size resets only the page and round-trips with catalog controls", () => {
  for (const invalid of [undefined, "12", "024", " 24", "49", "100", ["24", "24"]]) {
    assert.equal(parseCatalogPageSize(invalid), 12);
  }
  assert.equal(parseCatalogPageSize("24"), 24);
  assert.equal(parseCatalogPageSize("48"), 48);
  const path = "/ru/products";
  const origin = "https://shop.example";
  const query = {
    search: "winter", brand_search: "Acme", view: "list", sort_by: "created_at",
    currency: "EUR", min_price: "1.5", attribute_filters: "color=red", page: "4",
    per_page: ["24", "48"], cart_id: "private",
  };
  const changed = new URL(catalogPageSizeHref(path, query, 48), origin);
  assert.deepEqual(Object.fromEntries(changed.searchParams), {
    search: "winter", brand_search: "Acme", view: "list", sort_by: "created_at",
    currency: "EUR", min_price: "1.5", attribute_filters: "color=red", per_page: "48",
  });
  assert.equal(new URL(catalogPageSizeHref(path, changed.searchParams, 12), origin).searchParams.has("per_page"), false);
  assert.equal(new URL(catalogViewHref(path, changed.searchParams, 2, "grid"), origin).searchParams.get("per_page"), "48");
  assert.equal(new URL(resetCatalogFilters(path, changed.searchParams), origin).searchParams.get("per_page"), "48");
  const card = storefrontProductHref("ru", "cup", "aaaaaaaa-1111-4444-abcd-111111111111", "EUR", Object.fromEntries(changed.searchParams));
  const back = new URL(storefrontCatalogReturnHref("ru", new URL(card, origin).search), origin);
  assert.equal(back.searchParams.get("per_page"), "48");
  assert.equal(new URL(storefrontCatalogReturnHref("ru", "?per_page=24&per_page=24"), origin).searchParams.has("per_page"), false);
});

test("removing active price bounds keeps the other catalog scope without a buyer URL cap", () => {
  const categoryId = "aaaaaaaa-1111-4444-abcd-111111111111";
  const tagId = "bbbbbbbb-1111-4444-abcd-111111111111";
  const brandId = "cccccccc-1111-4444-abcd-111111111111";
  const attrs = Array.from({ length: 6 }, (_, i) => `style${i}=${"é".repeat(256)}`).join(";");
  for (const range of [{ minPrice: "0.000000" }, { maxPrice: "0" }, { minPrice: "1.230000", maxPrice: "3.50" }]) {
    const href = clearCatalogPriceHref("/ru/products", {
      categoryId, tagId, brandId, ...range, currencyCode: "EUR", brandSearch: "Acme",
      sortBy: "created_at", sortDirection: "asc", view: "list", perPage: 48,
    }, attrs, "boots");
    const url = new URL(href, "https://shop.example");
    assert.deepEqual(Object.fromEntries(url.searchParams), {
      search: "boots", category_id: categoryId, tag_id: tagId, brand_id: brandId, currency: "EUR",
      brand_search: "Acme", sort_by: "created_at", sort_direction: "asc", view: "list",
      per_page: "48", attribute_filters: attrs,
    });
  }
});

test("catalog retry preserves the requested bounded page and normalized controls", () => {
  const category = "aaaaaaaa-1111-4444-abcd-111111111111";
  const context = {
    categoryId: category.toUpperCase(),
    currencyCode: "eur",
    sortBy: "created_at",
    sortDirection: "asc",
  };
  const attrs = "color=blue;size=m";
  for (const path of ["/ru/products", "/products"]) {
    const href = catalogAppliedAttributesHref(path, context, attrs, "winter boots", 4);
    const url = new URL(href, "https://shop.example");
    assert.equal(url.pathname, path);
    assert.deepEqual(Object.fromEntries(url.searchParams), {
      search: "winter boots",
      category_id: category,
      sort_by: "created_at",
      sort_direction: "asc",
      currency: "EUR",
      attribute_filters: attrs,
      page: "4",
    });
    assert.equal(catalogAppliedAttributesHref(path, context, attrs, "winter boots", 2_147_483_648),
                 catalogAppliedAttributesHref(path, context, attrs, "winter boots"));
  }
});

test("storefront facet discovery sends at most eight valid, unique owner codes", () => {
  const attributeOptions = [" Color ", "COLOR", "", "color=blue", "x".repeat(129),
    ...Array.from({ length: 10 }, (_, index) => `size${index}`),
  ].map((value) => ({ value, label: value }));
  assert.deepEqual(buildCatalogFacetCodes({ categoryOptions: [], attributeOptions }),
    ["color", "size0", "size1", "size2", "size3", "size4", "size5", "size6"]);
});

test("applied attribute chips use unique labels and remove only one semantic pair", () => {
  const filters = [" Color = red ", "color=red", "color=Red", "size=m", "stale=x"];
  const options = [{ value: "size", label: "Размер" }];
  const facets = [{ code: "color", label: "Цвет", values: [{ value: "red", label: "Красный" }] }];
  const chips = appliedCatalogAttributeChips(filters, facets, options);
  assert.deepEqual(chips.map(({ attributeLabel, valueLabel }) => [attributeLabel, valueLabel]), [
    ["Цвет", "Красный"], ["Цвет", "Red"], ["Размер", "m"], ["stale", "x"],
  ]);
  const remaining = serializeAttributeFilters(toggleAttributeFilter(filters, chips[0].code, chips[0].value));
  const url = new URL(catalogAppliedAttributesHref("/ru/products", {
    categoryId: "aaaaaaaa-1111-4444-abcd-111111111111",
    currencyCode: "eur",
    sortBy: "created_at",
    sortDirection: "asc",
  }, remaining, "boots"), "https://shop.example");
  assert.deepEqual(Object.fromEntries(url.searchParams), {
    search: "boots",
    category_id: "aaaaaaaa-1111-4444-abcd-111111111111",
    currency: "EUR",
    sort_by: "created_at",
    sort_direction: "asc",
    attribute_filters: "color=Red;size=m;stale=x",
  });
  assert.equal(appliedCatalogAttributeChips(filters, [{ code: "color" }], options)[0].valueLabel, "red");
});

test("clear search retains applied catalog filters without imposing the buyer URL budget", () => {
  const category = "aaaaaaaa-1111-4444-abcd-111111111111";
  const attributeFilters = "style=" + "é".repeat(1500) + ";size=m";
  const url = new URL(clearCatalogSearchHref("/ru/products", {
    categoryId: category.toUpperCase(),
    currencyCode: "eur",
    sortBy: "created_at",
    sortDirection: "asc",
  }, attributeFilters), "https://shop.example");
  assert.equal(url.pathname, "/ru/products");
  assert.ok(url.search.length > 8192);
  assert.deepEqual(Object.fromEntries(url.searchParams), {
    attribute_filters: attributeFilters,
    category_id: category,
    currency: "EUR",
    sort_by: "created_at",
    sort_direction: "asc",
  });
});

test("empty catalog recovery preserves only the category, currency, and sort", () => {
  const category = "aaaaaaaa-1111-4444-abcd-111111111111";
  assert.equal(
    recoverEmptyCatalogHref("/ru/products", {
      categoryId: category.toUpperCase(),
      currencyCode: "eur",
      sortBy: "created_at",
      sortDirection: "asc",
    }),
    `/ru/products?category_id=${category}&sort_by=created_at&sort_direction=asc&currency=EUR`,
  );
  assert.equal(
    recoverEmptyCatalogHref("/products", {
      categoryId: "00000000-0000-0000-0000-000000000000",
      currencyCode: "not a currency",
      sortBy: "invalid",
      sortDirection: "invalid",
    }),
    "/products",
  );
});

test("Product share links carry only the public identity and an exact SKU", () => {
  const origin = "https://store.example.com";
  const productId = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
  const variantId = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
  const path = "/ru/products/cup?cart_id=private&currency=EUR&quantity=8&variant_id=old#details";
  const base = origin + "/ru/products/cup?product_id=" + productId;
  assert.equal(productShareUrl(origin, path, productId, variantId), base + "&variant_id=" + variantId);
  assert.equal(productShareUrl(origin, path, productId, "invalid"), base);
  assert.equal(productShareUrl(origin, path, productId), base);
  assert.throws(() => productShareUrl(origin, "//another.example/products/cup", productId));
  assert.throws(() => productShareUrl(origin, "https://user:private@store.example.com/cup", productId));
});

test("catalog page routes use whole GraphQL Int values and recover after pages disappear", () => {
  for (const invalid of [undefined, [], ["1", "3"], "", "0", "-2", "+2", " 2", "2\n", "2x", "2.0", "2147483648"])
    assert.equal(parseCatalogPage(invalid), 1);
  assert.equal(parseCatalogPage("002"), 2);
  assert.equal(parseCatalogPage("2147483647"), 2147483647);
  assert.deepEqual(catalogPageTargets(1, 12, 25, true, false), { previous: null, next: 2 });
  assert.deepEqual(catalogPageTargets(2, 12, 25, false, false), { previous: 1, next: null });
  assert.deepEqual(catalogPageTargets(5, 12, 25, false, true), { previous: 1, next: null });
  assert.deepEqual(catalogPageTargets(1, 12, 0, false, true), { previous: null, next: null });
});

test("numbered catalog jumps require a consistent bounded owner slice", () => {
  assert.equal(verifiedCatalogLastPage(1, 12, 0, true, 1), null);
  assert.equal(verifiedCatalogLastPage(5, 12, 120, true, 12), 10);
  assert.equal(verifiedCatalogLastPage(3, 12, 25, false, 1), 3);
  assert.equal(verifiedCatalogLastPage(3, 12, 25, true, 1), null);
  assert.equal(verifiedCatalogLastPage(2, 12, 25, true, 1), null);
  assert.equal(verifiedCatalogLastPage(4, 12, 25, false, 0), null);
  assert.equal(verifiedCatalogLastPage(1, 0, 25, true, 12), null);
  assert.equal(verifiedCatalogLastPage(1, 1, 2147483648, true, 1), null);
  assert.deepEqual(standaloneCatalogPageTargets(2, true, false), { previous: 1, next: 3 });
  assert.deepEqual(standaloneCatalogPageTargets(4, true, true), { previous: 1, next: null });
  assert.deepEqual(standaloneCatalogPageTargets(2147483647, true, false), { previous: 2147483646, next: null });
});

test("shop category cards link the admitted roots and bounded direct children in owner order", () => {
  const { parsePricingUuid } = loadTypeScriptCore(
    new URL("../../rustok-pricing/src/core.ts", import.meta.url), ["parsePricingUuid"],
  );
  const { buildShopCategoryCards } = loadTypeScriptCore(
    new URL("./catalog/shop-categories.ts", import.meta.url), ["buildShopCategoryCards"], { parsePricingUuid },
  );
  const id = (n) => `00000000-0000-0000-0000-${String(n).padStart(12, "0")}`;
  const row = (n, parentId, name) => ({ value: id(n), name, label: `Filter path ${n}`, parentId });
  const rows = [
    row(10, id(1), "Duplicated child"),
    row(11, id(1), " Подкатегория "),
    row(1, null, " Категория "),
    row(11000, id(11), "Grandchild"),
    { ...row(10, id(1), "Conflicting child"), value: `{${id(10)}}` },
    row(12, id(1), ""),
    row(13, id(1), "Ещё"),
    row(14, id(1), "Over child limit"),
    row(280, null, "Ambiguous root"),
    row(280, id(1), "Duplicate root"),
    row(290, id(290), "Self-parented"),
    row(299, id(290), "Not promoted"),
    row(300, "unknown", "Malformed parent"),
    row(301, id(302), "Orphan"),
    row(303, undefined, "Missing parent field"),
    row(0, null, "Nil"),
    ...Array.from({ length: 8 }, (_, index) => row(index + 2, null, "Root")),
  ];
  const cards = buildShopCategoryCards("/ru/products", rows);
  assert.deepEqual(cards.map(({ root }) => root.id), Array.from({ length: 8 }, (_, index) => id(index + 1)));
  assert.equal(cards[0].root.label, "Категория");
  assert.equal(cards[0].root.href, `/ru/products?category_id=${id(1)}`);
  assert.deepEqual(cards[0].children.map(({ label }) => label), ["Подкатегория", "Filter path 12", "Ещё"]);
  assert.equal(cards[0].children[0].href, `/ru/products?category_id=${id(11)}`);
  assert.ok(cards.slice(1).every(({ children }) => children.length === 0));
});

test("Shop category images use the separate category-only operation and the current storefront tenant", async () => {
  const option = {
    value: "99999999-0000-0000-0000-000000000001",
    name: "Cameras",
    label: "Cameras",
    parentId: null,
    imageUrl: "https://cdn.example/categories/cameras.webp",
  };
  const result = await fetchShopCategoryOptions(async ({ query, variables, tenant }) => {
    assert.match(query, /shopPreview: true/);
    assert.match(query, /categoryOptions \{ value label name parentId imageUrl \}/);
    assert.doesNotMatch(query, /attributeOptions|imageMediaId/);
    assert.deepEqual(variables, { locale: "en" });
    assert.equal(tenant, "demo");
    return { data: { storefrontCatalogSearchOptions: { categoryOptions: [option] } } };
  }, "en", "demo");
  assert.deepEqual(result, [option]);
});

test("the Shop new arrivals catalog link keeps exact publication sorting without carrying filters", () => {
  const url = new URL(newestPublishedCatalogHref("ru"), "https://store.example");
  assert.equal(url.pathname, "/ru/products");
  assert.equal(url.search, "?sort_by=published_at&sort_direction=desc");
  assert.deepEqual(
    normalizeCatalogSort(url.searchParams.get("sort_by"), url.searchParams.get("sort_direction")),
    newestPublishedCatalogSort,
  );
});

test("pagination replaces only page, including recovery to the canonical first-page URL", () => {
  const base = "/en/products";
  const query = { page: ["2", "3"], attribute_filters: "color=blue", cart_id: "cart", campaign: ["a", "b"], quantity: "" };
  for (const page of [1, 2]) {
    const url = new URL(catalogPageHref(base, query, page), "https://shop.example");
    assert.equal(url.pathname, base);
    assert.deepEqual(url.searchParams.getAll("page"), page === 1 ? [] : ["2"]);
    url.searchParams.delete("page");
    assert.deepEqual([...url.searchParams], [
      ["attribute_filters", "color=blue"],
      ["cart_id", "cart"],
      ["campaign", "a"],
      ["campaign", "b"],
      ["quantity", ""],
    ]);
  }
});

test("published rows survive unavailable catalog search options", async () => {
  const page = { items: [{ id: "remote-product" }], total: 1, page: 1, perPage: 12, hasNext: false };
  const result = await loadStorefrontCatalog(
    async ({ query }) => query.includes("query StorefrontProductCatalog(")
      ? { data: { storefrontProductCatalog: page } }
      : { errors: [{ message: "Product schema provider unavailable" }] },
    "en",
    { page: 1 },
    "fixture",
  );
  assert.deepEqual(result.products, { status: "fulfilled", value: page });
  assert.equal(result.searchOptions.status, "rejected");
});

test("available search options do not turn a catalog read failure into an empty list", async () => {
  const options = { categoryOptions: [], attributeOptions: [] };
  const result = await loadStorefrontCatalog(
    async ({ query }) => query.includes("query StorefrontCatalogSearchOptions(")
      ? { data: { storefrontCatalogSearchOptions: options } }
      : { errors: [{ message: "Product catalog provider unavailable" }] },
    "en",
    { page: 1 },
    "fixture",
  );
  assert.equal(result.products.status, "rejected");
  assert.equal(result.products.reason.message, "Product catalog provider unavailable");
  assert.deepEqual(result.searchOptions, { status: "fulfilled", value: options });
});

test("malformed catalog envelopes do not become authoritative empty results", async () => {
  const graphql = async () => ({ data: {} });
  await assert.rejects(fetchStorefrontProducts(graphql, "en"), /catalog response is unavailable/);
  await assert.rejects(
    fetchStorefrontProducts(async () => ({ data: { storefrontProductCatalog: {} } }), "en"),
    /catalog response is unavailable/,
  );
  await assert.rejects(fetchStorefrontProduct(graphql, { handle: "cup" }), /catalog response is unavailable/);
  await assert.rejects(fetchCatalogSearchOptions(graphql, "en"), /options response is unavailable/);
  await assert.rejects(
    fetchCatalogSearchOptions(async () => ({
      data: { storefrontCatalogSearchOptions: { categoryOptions: [] } },
    }), "en"),
    /options response is unavailable/,
  );
  await assert.rejects(fetchStorefrontCatalogFacets(graphql, "en", undefined, ["color"]), /facets response is unavailable/);
});

test("explicit empty owner results still load successfully", async () => {
  const catalog = { items: [], total: 0, page: 1, perPage: 12, hasNext: false };
  const options = { categoryOptions: [], attributeOptions: [] };
  const graphql = async () => ({
    data: {
      storefrontProduct: null,
      storefrontProductCatalog: catalog,
      storefrontCatalogSearchOptions: options,
      storefrontProductCatalogFacets: [],
    },
  });
  assert.equal(await fetchStorefrontProduct(graphql, { handle: "cup" }), null);
  assert.deepEqual(await fetchStorefrontProducts(graphql, "en"), catalog);
  assert.deepEqual(await fetchCatalogSearchOptions(graphql, "en"), options);
  assert.deepEqual(await fetchStorefrontCatalogFacets(graphql, "en", undefined, ["color"]), []);
});

test("specifications localizes boolean values and formats attributes correctly", () => {
  const enLabels = buildProductSpecificationLabels("en");
  const ruLabels = buildProductSpecificationLabels("ru");
  const frLabels = buildProductSpecificationLabels("fr-FR");
  assert.equal(frLabels.title, "Caractéristiques");
  assert.equal(formatSpecificationValue({ valueType: "boolean" }, "true", frLabels), "Oui");


  assert.equal(formatSpecificationValue({ valueType: "boolean" }, "true", enLabels), "Yes");
  assert.equal(formatSpecificationValue({ valueType: "boolean" }, "false", enLabels), "No");
  assert.equal(formatSpecificationValue({ valueType: "boolean" }, "true", ruLabels), "Да");
  assert.equal(formatSpecificationValue({ valueType: "boolean" }, "false", ruLabels), "Нет");
  assert.equal(formatSpecificationValue({ valueType: "text" }, "cotton", enLabels), "cotton");

  const sampleProduct = {
    attributes: [
      {
        code: "organic",
        label: "Organic Material",
        valueType: "boolean",
        isLocalized: false,
        values: [{ text: "true" }],
      },
      {
        code: "color",
        label: "Color",
        valueType: "text",
        isLocalized: true,
        values: [{ text: "Navy Blue" }],
      },
      {
        code: "empty_attr",
        label: "Empty",
        valueType: "text",
        isLocalized: false,
        values: [],
      },
    ],
  };

  const rows = buildProductSpecifications(sampleProduct, enLabels);
  assert.equal(rows.length, 2); // empty_attr dropped
  assert.equal(rows[0].code, "organic");
  assert.equal(rows[0].value, "Yes");
  assert.equal(rows[1].code, "color");
  assert.equal(rows[1].value, "Navy Blue");
});

test("fetchStorefrontProducts propagates GraphQL errors (anti-swallowing)", async () => {
  const mockFailingGraphql = async () => ({
    errors: [{ message: "Database connection failed" }],
  });

  await assert.rejects(
    async () => {
      await fetchStorefrontProducts(mockFailingGraphql, "en");
    },
    {
      name: "Error",
      message: "Database connection failed",
    }
  );
});

test("fetchStorefrontProduct propagates GraphQL errors (anti-swallowing)", async () => {
  const mockFailingGraphql = async () => ({
    errors: [{ message: "Product query error" }],
  });

  await assert.rejects(
    async () => {
      await fetchStorefrontProduct(mockFailingGraphql, { handle: "widget-1" }, "en");
    },
    {
      name: "Error",
      message: "Product query error",
    }
  );
});

test("buyer links and the return link round-trip only catalog discovery state", () => {
  const { parsePricingUuid } = loadTypeScriptCore(
    new URL("../../rustok-pricing/src/core.ts", import.meta.url), ["parsePricingUuid"],
  );
  // Exercise the actual route policy without loading the Next.js pricing barrel in Node.
  const { buyerHref } = loadTypeScriptCore(
    new URL("./catalog/buyer.ts", import.meta.url), ["buyerHref"], { parsePricingUuid },
  );
  const id = "00000000-0000-0000-0000-000000000001";
  const category = "00000000-0000-0000-0000-000000000002";
  const origin = "https://shop.example";
  const query = {
    search: "Café & tea", category_id: category, tag_id: id, brand_id: id, brand_search: " Café ",
    sort_by: "created_at", sort_direction: "asc", attribute_filters: "material=steel",
    currency: "EUR", min_price: "12.50", max_price: "75", view: "list", page: "2",
    product_id: "other", variant_id: "other", cart_id: "other", return_to: "//other.test",
  };
  const href = storefrontProductHref("ru", "cup", id, "EUR", standaloneCatalogCardQuery(query, 3));
  assert.equal(query.page, "2", "card link cannot mutate the original query");
  assert.equal(standaloneCatalogCardQuery(query, 1).page, undefined);
  const product = new URL(href, origin);
  assert.equal(product.searchParams.get("product_id"), id);
  assert.equal(product.searchParams.has("variant_id"), false);
  const buyerEdit = new URL(buyerHref(product.pathname, product.search, id,
    { values: {}, variant: null, status: "incomplete" },
    { currencyCode: "EUR", priceListId: id }, "2"), origin);
  buyerEdit.searchParams.set("variant_id", id);
  buyerEdit.searchParams.set("cart_id", id);
  assert.equal(buyerEdit.searchParams.get("quantity"), "2");
  const catalog = new URL(storefrontCatalogReturnHref("ru", buyerEdit.search), origin);
  assert.equal(catalog.origin, origin);
  assert.equal(catalog.pathname, "/ru/products");
  assert.deepEqual(Object.fromEntries(catalog.searchParams), {
    search: "Café & tea", category_id: category, tag_id: id, brand_id: id, brand_search: "Café",
    sort_by: "created_at", sort_direction: "asc", attribute_filters: "material=steel",
    currency: "EUR", min_price: "12.50", max_price: "75", view: "list", page: "3",
  });
  assert.equal(storefrontCatalogReturnHref("en", "?page=2&page=9&category_id=invalid&return_to=//other.test"), "/en/products");
  assert.equal(storefrontCatalogReturnHref("en", "?brand_search=one&brand_search=two"), "/en/products");
  assert.equal(storefrontCatalogReturnHref("en", "?brand_search=" + "a".repeat(129)), "/en/products");
  const attributeFilters = Array.from({ length: 6 }, (_, index) => `style=${"é".repeat(256 - index)}`).join(";");
  const nearLimit = storefrontProductHref("en", "cup", id, "EUR", {
    attribute_filters: attributeFilters.split(";").slice(0, 5).join(";"), page: "3",
  });
  assert.equal(new URL(nearLimit, origin).searchParams.has("attribute_filters"), true);
  const oversized = storefrontProductHref("en", "cup", id, "EUR", {
    attribute_filters: attributeFilters, page: "3",
  });
  assert.equal(new URL(oversized, origin).searchParams.has("attribute_filters"), false);
  // An existing incoming Product URL below the buyer limit must not be truncated again on the way back.
  const incoming = new URLSearchParams({ attribute_filters: attributeFilters, page: "3", cart_id: id });
  assert.equal(new URL(storefrontCatalogReturnHref("en", incoming.toString()), origin).searchParams.get("attribute_filters"), attributeFilters);
  incoming.set("attribute_filters", Array(3).fill(attributeFilters).join(";"));
  const boundedReturn = new URL(storefrontCatalogReturnHref("en", incoming.toString()), origin);
  assert.equal(boundedReturn.searchParams.has("attribute_filters"), false);
  assert.equal(boundedReturn.searchParams.get("page"), "3");
});
test("catalog links and the pricing read keep the Product UUID when locale slugs collide", async () => {
  const fallback = "00000000-0000-0000-0000-000000000001";
  const local = "00000000-0000-0000-0000-000000000002";
  for (const locale of ["en", "ru"]) {
    const url = new URL(storefrontProductHref(locale, "cup", fallback), "https://shop.example");
    const competing = new URL(storefrontProductHref(locale, "cup", local), "https://shop.example");
    assert.equal(url.pathname, competing.pathname);
    assert.notEqual(url.href, competing.href);
    const subject = storefrontProductSubject("cup", url.searchParams.get("product_id"));
    const product = await fetchStorefrontProduct(async ({ variables }) => {
      assert.deepEqual(variables, { id: fallback, locale, includePrimaryBrand: true });
      return { data: { storefrontProduct: { id: fallback } } };
    }, subject, locale);
    assert.equal(product.id, fallback);
  }
  assert.deepEqual(storefrontProductSubject("cup", undefined), { handle: "cup" });
  assert.throws(() => storefrontProductSubject("cup", [fallback, local]));
  await assert.rejects(fetchStorefrontProduct(
    async () => ({ data: { storefrontProduct: { id: local } } }),
    { id: fallback },
  ), /does not match/);
  await assert.rejects(fetchStorefrontProductPricing(async ({ variables }) => {
    assert.equal(variables.id, fallback);
    assert.equal(variables.handle, undefined);
    return { data: { storefrontPricingProduct: { id: local } } };
  }, fallback, "ru", { currencyCode: "USD" }), /does not match/);
});


test("brand catalog uses an exact UUID and forwards pagination without a title search", async () => {
  const brandId = "00000000-0000-0000-0000-0000000000ab";
  const page = { items: [], total: 24, page: 2, perPage: 24, hasNext: false };
  const graphql = async ({ query, variables, tenant }) => {
    assert.match(query, /brandId: \$brandId/);
    assert.equal(variables.brandId, brandId);
    assert.equal(variables.filter.page, 2);
    assert.equal(variables.filter.perPage, 24);
    assert.equal(variables.filter.search, undefined);
    assert.equal(tenant, "fixture");
    return { data: { storefrontProductCatalog: page } };
  };
  assert.deepEqual(
    await fetchStorefrontProducts(graphql, "ru", { page: 2, perPage: 24 }, "fixture", brandId),
    page,
  );
  await assert.rejects(
    fetchStorefrontProducts(graphql, "ru", { page: 2 }, "fixture", "brand-name"),
  );
});
