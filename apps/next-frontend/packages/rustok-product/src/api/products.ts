/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

import {
  assertPricingGraphqlSuccess,
  assertPricingQuoteResponse,
  normalizePricingQuery,
  parsePricingUuid,
} from "@rustok/pricing-frontend/core";
import type { storefrontGraphql } from "@/shared/lib/graphql";
import type {
  ProductCatalogFacet,
  ProductCatalogCategoryOption,
  ProductCatalogSearchOptions,
  StorefrontCatalogFilter,
  StorefrontProductDetail,
  StorefrontProductListResponse,
  StorefrontProductPricingDetail,
} from "./types";
import { storefrontProductCatalogContext, type CatalogQuery } from "../catalog/pagination";

export type ProductGraphqlExecutor = typeof storefrontGraphql;
export type StorefrontProductSubject = { id: string } | { handle: string };

export function storefrontProductSubject(
  slug: string,
  productId: string | string[] | undefined,
): StorefrontProductSubject {
  if (productId === undefined) return { handle: slug };
  if (typeof productId !== "string") throw new Error("Invalid Product identifier");
  return { id: parsePricingUuid(productId) };
}

export function storefrontProductPath(locale: string, handle: string): string {
  return `/${encodeURIComponent(locale)}/products/${encodeURIComponent(handle)}`;
}

export function storefrontProductHref(
  locale: string,
  handle: string,
  id: string,
  currencyCode?: string,
  catalogQuery?: CatalogQuery,
): string {
  const productId = parsePricingUuid(id);
  const query = storefrontProductCatalogContext(catalogQuery ?? {});
  query.set("product_id", productId);
  const currency = currencyCode?.trim().toUpperCase();
  if (currency && /^[A-Z]{3}$/.test(currency)) query.set("currency", currency);
  return `${storefrontProductPath(locale, handle.trim() || productId)}?${query}`;
}

const STOREFRONT_PRODUCTS_QUERY = `
  query StorefrontProductCatalog($locale: String, $filter: StorefrontProductCatalogFilter, $brandId: UUID, $probePriceFilter: Boolean! = false) {
    storefrontProductCatalog(locale: $locale, filter: $filter, brandId: $brandId) {
      total
      page
      perPage
      hasNext
      priceFilterAvailable @include(if: $probePriceFilter)
      items {
        id
        status
        title
        handle
        sellerId
        vendor
        productType
        tags
        primaryImage {
          mediaId
          url
          altText
          position
        }
        priceFrom {
          currencyCode
          amount
          compareAtAmount
          onSale
        }
        createdAt
        publishedAt
      }
    }
  }
`;

const STOREFRONT_PRODUCT_QUERY = `
  query StorefrontCommerceProduct($locale: String, $id: UUID, $handle: String, $includePrimaryBrand: Boolean!) {
    storefrontProduct(locale: $locale, id: $id, handle: $handle) {
      id
      status
      sellerId
      vendor
      productType
      tags
      catalogTags { id name }
      publishedAt
      primaryCategoryId
      brands { brandId isPrimary }
      primaryBrand @include(if: $includePrimaryBrand) { id name }
      images {
        id
        mediaId
        url
        altText
        position
      }
      translations {
        locale
        title
        handle
        description
      }
      variantAxes {
        id attributeId code name position
        allowedValues { optionId value position }
      }
      variants {
        id
        imageId
        title
        sku
        combinationIdentity
        axisValues { attributeId optionId code label }
        inventoryPolicy
        inventoryQuantity
        inStock
        prices {
          currencyCode
          amount
          compareAtAmount
          onSale
        }
      }
      attributes {
        code
        label
        valueType
        isLocalized
        values {
          text
        }
      }
    }
  }
`;

const STOREFRONT_PRICING_PRODUCT_QUERY = `
  query StorefrontProductPricing(
    $locale: String,
    $id: UUID!,
    $currencyCode: String,
    $regionId: UUID,
    $priceListId: UUID,
    $channelId: UUID,
    $channelSlug: String,
    $quantity: Int
  ) {
    storefrontPricingProduct(
      locale: $locale,
      id: $id,
      currencyCode: $currencyCode,
      regionId: $regionId,
      priceListId: $priceListId,
      channelId: $channelId,
      channelSlug: $channelSlug,
      quantity: $quantity
    ) {
      id
      resolutionContext { currencyCode regionId priceListId channelId channelSlug quantity }
      resolvedAt
      variants {
        id
        effectivePrice {
          source { priceId kind ruleKind adjustmentPercent }
          currencyCode
          amount
          compareAtAmount
          discountPercent
          onSale
          priceListId
          channelId
          channelSlug
        }
      }
    }
  }
`;

const STOREFRONT_CATALOG_SEARCH_OPTIONS_QUERY = `
  query StorefrontCatalogSearchOptions($locale: String!) {
    storefrontCatalogSearchOptions(locale: $locale) {
      categoryOptions { value label name parentId }
      attributeOptions { value label }
    }
  }
`;

const STOREFRONT_SHOP_CATEGORIES_QUERY = `
  query StorefrontShopCategories($locale: String!) {
    storefrontCatalogSearchOptions(locale: $locale, shopPreview: true) {
      categoryOptions { value label name parentId imageUrl }
    }
  }
`;

/**
 * Bucket counts for typed EAV facets under the current storefront filter set.
 *
 * Facets are aggregated over the whole filtered catalog, so the request deliberately carries no
 * pagination: the owner counts every matching product, not one page.
 */
const STOREFRONT_CATALOG_FACETS_QUERY = `
  query StorefrontCatalogFacets(
    $locale: String,
    $filter: StorefrontProductCatalogFilter,
    $facetCodes: [String!]!
  ) {
    storefrontProductCatalogFacets(
      locale: $locale,
      filter: $filter,
      facetCodes: $facetCodes
    ) {
      code
      label
      valueType
      isLocalized
      isEnumerable
      isTruncated
      totalProducts
      values {
        value
        label
        count
      }
    }
  }
`;

type CatalogFilterVariables = {
  search?: string;
  categoryId?: string;
  tagId?: string;
  brandId?: string;
  minPrice?: string;
  maxPrice?: string;
  probePriceFilter?: boolean;
  sortBy?: string;
  sortDirection?: string;
  attributeFilters?: string[];
  currencyCode?: string;
  page?: number;
  perPage?: number;
};

function toCatalogFilterVariables(
  filter: StorefrontCatalogFilter | undefined,
  paginate: boolean,
): CatalogFilterVariables | undefined {
  if (!filter) return undefined;
  const variables: CatalogFilterVariables = {
    search: filter.search?.trim() || undefined,
    categoryId: filter.categoryId?.trim() || undefined,
    tagId: filter.tagId,
    brandId: filter.brandId,
    minPrice: filter.minPrice,
    maxPrice: filter.maxPrice,
    ...(paginate && filter.probePriceFilter === true ? { probePriceFilter: true } : {}),
    sortBy: filter.sortBy || undefined,
    sortDirection: filter.sortDirection || undefined,
    attributeFilters: filter.attributeFilters?.length
      ? filter.attributeFilters
      : undefined,
    currencyCode: filter.currencyCode?.trim().toUpperCase() || undefined,
    page: filter.page ?? 1,
    perPage: filter.perPage ?? 12,
  };
  if (!paginate) {
    delete variables.page;
    delete variables.perPage;
  }
  return variables;
}

export async function fetchCatalogSearchOptions(
  requestOrGraphql:
    | {
        graphql: ProductGraphqlExecutor;
        locale: string;
        token?: string | null;
        tenantSlug?: string | null;
        graphqlUrl?: string;
      }
    | ProductGraphqlExecutor,
  localeParam?: string,
  tenantSlugParam?: string | null,
): Promise<ProductCatalogSearchOptions> {
  let graphql: ProductGraphqlExecutor;
  let locale: string;
  let tenantSlug: string | null | undefined;
  let token: string | null | undefined;
  let baseUrl: string | undefined;

  if (typeof requestOrGraphql === "function") {
    graphql = requestOrGraphql;
    locale = localeParam || "";
    tenantSlug = tenantSlugParam;
  } else {
    graphql = requestOrGraphql.graphql;
    locale = requestOrGraphql.locale;
    tenantSlug = requestOrGraphql.tenantSlug;
    token = requestOrGraphql.token;
    baseUrl = requestOrGraphql.graphqlUrl;
  }

  const normLocale = locale.trim();
  if (!normLocale) {
    throw new Error("Catalog search options require a locale");
  }

  const response = await graphql<
    {
      storefrontCatalogSearchOptions: ProductCatalogSearchOptions;
    },
    { locale: string }
  >({
    query: STOREFRONT_CATALOG_SEARCH_OPTIONS_QUERY,
    variables: { locale: normLocale },
    tenant: tenantSlug ?? undefined,
    token: token ?? undefined,
    baseUrl,
  });

  if (response.errors?.length) {
    throw new Error(response.errors[0]?.message ?? "Catalog search options query failed");
  }

  const options = response.data?.storefrontCatalogSearchOptions;
  if (!options || !Array.isArray(options.categoryOptions) || !Array.isArray(options.attributeOptions))
    throw new Error("Catalog search options response is unavailable");
  return options;
}

export async function fetchShopCategoryOptions(
  graphql: ProductGraphqlExecutor,
  locale: string,
  tenantSlug: string | null,
): Promise<ProductCatalogCategoryOption[]> {
  const normLocale = locale.trim();
  if (!normLocale) throw new Error("Shop categories require a locale");
  const response = await graphql<{
    storefrontCatalogSearchOptions: { categoryOptions: ProductCatalogCategoryOption[] };
  }, { locale: string }>({
    query: STOREFRONT_SHOP_CATEGORIES_QUERY,
    variables: { locale: normLocale },
    tenant: tenantSlug ?? undefined,
  });
  if (response.errors?.length) {
    throw new Error(response.errors[0]?.message ?? "Shop categories query failed");
  }
  const options = response.data?.storefrontCatalogSearchOptions?.categoryOptions;
  if (!Array.isArray(options)) throw new Error("Shop categories are unavailable");
  return options;
}

export async function fetchStorefrontProducts(
  graphql: ProductGraphqlExecutor,
  locale: string,
  filter?: StorefrontCatalogFilter,
  tenantSlug?: string | null,
  brandId?: string,
): Promise<StorefrontProductListResponse> {
  const response = await graphql<
    {
      storefrontProductCatalog: StorefrontProductListResponse;
    },
    {
      locale?: string;
      filter?: CatalogFilterVariables;
      brandId?: string;
      probePriceFilter?: boolean;
    }
  >({
    query: STOREFRONT_PRODUCTS_QUERY,
    variables: {
      locale: locale.trim() || undefined,
      filter: toCatalogFilterVariables(filter, true),
      ...(filter?.probePriceFilter === true ? { probePriceFilter: true } : {}),
      ...(brandId === undefined ? {} : { brandId: parsePricingUuid(brandId) }),
    },
    tenant: tenantSlug ?? undefined,
  });

  if (response.errors?.length) {
    throw new Error(response.errors[0]?.message ?? "Product catalog query failed");
  }
  const catalog = response.data?.storefrontProductCatalog;
  if (
    !catalog ||
    !Array.isArray(catalog.items) ||
    !Number.isSafeInteger(catalog.total) || catalog.total < 0 ||
    !Number.isSafeInteger(catalog.page) || catalog.page < 1 ||
    !Number.isSafeInteger(catalog.perPage) || catalog.perPage < 1 ||
    typeof catalog.hasNext !== "boolean"
  ) throw new Error("Product catalog response is unavailable");
  return catalog;
}

export async function loadStorefrontCatalog(
  graphql: ProductGraphqlExecutor,
  locale: string,
  filter: StorefrontCatalogFilter,
  tenantSlug?: string | null,
) {
  const [products, searchOptions] = await Promise.allSettled([
    fetchStorefrontProducts(graphql, locale, filter, tenantSlug),
    fetchCatalogSearchOptions(graphql, locale, tenantSlug),
  ]);
  return { products, searchOptions };
}

/**
 * Loads the owner-counted facets for the requested attribute codes.
 *
 * The caller derives the codes from the same catalog search options it renders as filter inputs
 * (`buildCatalogFacetCodes`); the owner answers in that order and ignores unknown codes.
 */
export async function fetchStorefrontCatalogFacets(
  graphql: ProductGraphqlExecutor,
  locale: string,
  filter: StorefrontCatalogFilter | undefined,
  facetCodes: readonly string[],
  tenantSlug?: string | null,
): Promise<ProductCatalogFacet[]> {
  const codes = facetCodes
    .map((code) => code.trim())
    .filter((code) => code.length > 0);
  if (codes.length === 0) return [];

  const response = await graphql<
    {
      storefrontProductCatalogFacets: ProductCatalogFacet[];
    },
    {
      locale?: string;
      filter?: CatalogFilterVariables;
      facetCodes: string[];
    }
  >({
    query: STOREFRONT_CATALOG_FACETS_QUERY,
    variables: {
      locale: locale.trim() || undefined,
      filter: toCatalogFilterVariables(filter, false),
      facetCodes: codes,
    },
    tenant: tenantSlug ?? undefined,
  });

  if (response.errors?.length) {
    throw new Error(response.errors[0]?.message ?? "Catalog facets query failed");
  }

  const facets = response.data?.storefrontProductCatalogFacets;
  if (!Array.isArray(facets))
    throw new Error("Catalog facets response is unavailable");
  return facets;
}

export async function fetchStorefrontProduct(
  graphql: ProductGraphqlExecutor,
  subject: StorefrontProductSubject,
  locale?: string,
  tenantSlug?: string | null,
  options: { includePrimaryBrand?: boolean } = {},
): Promise<StorefrontProductDetail | null> {
  const selector = "id" in subject
    ? { id: parsePricingUuid(subject.id) }
    : { handle: subject.handle.trim() };
  if ("handle" in selector && !selector.handle) return null;

  const response = await graphql<
    {
      storefrontProduct: StorefrontProductDetail | null;
    },
    {
      locale?: string;
      id?: string;
      handle?: string;
      includePrimaryBrand: boolean;
    }
  >({
    query: STOREFRONT_PRODUCT_QUERY,
    variables: {
      ...selector,
      locale: locale?.trim() || undefined,
      includePrimaryBrand: options.includePrimaryBrand ?? true,
    },
    tenant: tenantSlug ?? undefined,
  });

  // A failed/partial catalog read is not an authoritative "not found" or a usable tuple matrix.
  if (response.errors?.length) {
    throw new Error(response.errors[0]?.message ?? "Product query failed");
  }
  if (!response.data || response.data.storefrontProduct === undefined)
    throw new Error("Product catalog response is unavailable");
  const product = response.data.storefrontProduct;
  if (product === null) return null;
  if (typeof product !== "object" || typeof product.id !== "string" || !product.id)
    throw new Error("Product catalog response is unavailable");
  if ("id" in selector && product.id !== selector.id)
    throw new Error("Product response does not match the selected identifier");
  return product;
}

export type StorefrontPricingOptions = {
  currencyCode?: string;
  regionId?: string;
  priceListId?: string;
  channelId?: string;
  channelSlug?: string;
  quantity?: number;
};

export async function fetchStorefrontProductPricing(
  graphql: ProductGraphqlExecutor,
  productId: string,
  locale?: string,
  currencyOrOptions?: string | StorefrontPricingOptions,
  tenantSlug?: string | null,
  token?: string | null,
): Promise<StorefrontProductPricingDetail | null> {
  const id = parsePricingUuid(productId);

  const options: StorefrontPricingOptions =
    typeof currencyOrOptions === "string"
      ? { currencyCode: currencyOrOptions }
      : (currencyOrOptions ?? {});

  const request = normalizePricingQuery({ ...options, locale });
  if (!request.currencyCode)
    throw new Error("A buyer quote requires a currency");

  const response = await graphql<
    {
      storefrontPricingProduct: StorefrontProductPricingDetail | null;
    },
    {
      locale?: string;
      id: string;
      currencyCode?: string;
      regionId?: string;
      priceListId?: string;
      channelId?: string;
      channelSlug?: string;
      quantity?: number;
    }
  >({
    query: STOREFRONT_PRICING_PRODUCT_QUERY,
    variables: {
      id,
      locale: request.locale ?? undefined,
      currencyCode: request.currencyCode,
      regionId: request.regionId ?? undefined,
      priceListId: request.priceListId ?? undefined,
      channelId: request.channelId ?? undefined,
      channelSlug: request.channelSlug ?? undefined,
      quantity: request.quantity ?? undefined,
    },
    tenant: tenantSlug ?? undefined,
    token: token ?? undefined,
  });

  assertPricingGraphqlSuccess(response);
  const pricing = response.data?.storefrontPricingProduct;
  if (!response.data || pricing === undefined)
    throw new Error("Pricing response is unavailable");
  if (!pricing) return pricing;
  if (pricing.id !== id)
    throw new Error("Pricing response does not match the selected Product");
  // A requested quote with missing/mismatched metadata is unavailable, never raw-price inspection.
  assertPricingQuoteResponse(pricing, request);
  return pricing;
}
