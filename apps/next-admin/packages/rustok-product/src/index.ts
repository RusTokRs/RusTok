/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

import { registerAdminModule } from '@/modules/registry';
import {
  graphqlRequest,
  type AdminGraphqlExecutor,
  type GqlOpts
} from '@/lib/graphql';
import type {
  ProductListItem,
  ProductDetail,
  ProductTranslation,
  ProductAttributeSummary,
  CatalogCategorySummary,
  ProductCatalogSearchOption,
  ProductCatalogFacet
} from './api/types';
import { productNavItems } from './nav';
import { parsePriceAmount } from './money';
import type { CreateVariantInput } from './api/products';
export { initialVariantInput } from './variant-draft';
export {
  isVariantCreateInput,
  isVariantId,
  isVariantRevision,
  isVariantUpdateInput,
  isVariantLifecycleRefusalCode
} from './variant-create';

registerAdminModule({
  id: 'product',
  name: 'Product Catalog',
  navItems: productNavItems
});

export { productNavItems } from './nav';
export { parsePriceAmount, salePercent, discountedPrice } from './money';
export {
  normalizeProductAdminPagination,
  normalizeProductAdminPageForTotal,
  MAX_PRODUCT_ADMIN_PAGE,
  MAX_PRODUCT_ADMIN_PAGE_SIZE
} from './product-list-pagination';
import { normalizeProductAdminPagination } from './product-list-pagination';
export * from './api/types';
export * from './attribute-value-state';
export * from './api/categories';
export * from './api/brands';
export { BrandsPage } from './pages/brands-page';
export { BrandsTable } from './components/brands/brands-table';
export { BrandCreateDialog } from './components/brands/brand-create-dialog';
export * from './api/attributes';
export * from './api/attribute-lifecycle';
export * from './attribute-lifecycle';
export {
  ATTRIBUTE_DEFINITION_INTENT_QUERY_KEY,
  PRODUCT_VARIANT_INTENT_QUERY_KEY
} from './write-journal';
export * from './api/products';
export * from './api/write-outcome';
export type {
  ProductAxesWriteRequest,
  ProductVariantCreateRequest,
  ProductVariantUpdateRequest,
  ProductVariantDeleteRequest,
  ProductImageAddRequest,
  ProductImageUpdateRequest,
  ProductImageDeleteRequest,
  ProductImageReorderRequest,
  ProductImageWriteOperation,
  ProductWriteRequests,
  ProductWriteHandlers,
  ProductSavePayload,
  ProductWriteOutcome,
  ProductWriteAcknowledgement,
  ProductWriteScope
} from './write-attempt';
export * from './api/relations';
export * from './api/pricing';
export * from './api/bundles';
export * from './components/categories/categories-table';
export * from './components/categories/category-create-dialog';
export * from './components/attributes/attributes-table';
export * from './components/attributes/attribute-lifecycle-card';
export * from './components/attributes/attribute-create-dialog';
export * from './components/attributes/attribute-options-dialog';
export * from './components/attributes/attribute-schemas-card';
export * from './components/attributes/schema-authoring-card';
export * from './components/products/product-header-bar';
export * from './components/products/product-general-card';
export * from './components/products/product-category-card';
export * from './components/products/product-variants-card';
export * from './components/products/product-variant-axes-card';
export * from './components/products/product-media-card';
export * from './components/products/product-relations-card';
export * from './components/products/product-relation-add-dialog';
export * from './components/products/product-bundle-card';
export * from './components/products/product-bundle-item-dialog';
export * from './components/products/product-seo-card';
export * from './components/products/product-table';
export * from './components/bundles/bundles-table';
export * from './components/bundles/bundle-create-dialog';
export * from './pages/categories-page';
export * from './pages/attributes-page';
export * from './pages/product-editor-page';
export * from './pages/bundles-page';

export const PRODUCTS_QUERY = `
query ProductAdminProducts($tenantId: UUID!, $locale: String, $filter: AdminProductCatalogFilter) {
  adminProductCatalog(tenantId: $tenantId, locale: $locale, filter: $filter) {
    total
    page
    perPage
    hasNext
    items {
      id
      status
      title
      handle
      sellerId
      vendor
      productType
      shippingProfileSlug
      primaryCategoryId
      tags
      createdAt
      publishedAt
    }
  }
}`;

export const PRODUCT_QUERY = `
query ProductAdminProduct($tenantId: UUID!, $id: UUID!, $locale: String) {
  product(tenantId: $tenantId, id: $id, locale: $locale) {
    id
    status
    sellerId
    vendor
    productType
    shippingProfileSlug
    primaryCategoryId
    tags
    createdAt
    updatedAt
    publishedAt
    translations {
      locale
      title
      handle
      description
      metaTitle
      metaDescription
    }
    variants {
      id
      sku
      barcode
      title
      inventoryQuantity
      inventoryPolicy
      inStock
      prices {
        currencyCode
        amount
        compareAtAmount
        onSale
      }
    }
    images {
      id
      mediaId
      url
      altText
      position
    }
  }
}`;

export const PRODUCT_ATTRIBUTES_QUERY = `
query ProductCatalogSearchAttributes($tenantId: UUID!, $locale: String!) {
  productAttributes(tenantId: $tenantId, locale: $locale) {
    items {
      id
      code
      valueType
      isFilterable
      isSortable
      scope
      label
    }
  }
}`;

export const CATALOG_CATEGORIES_QUERY = `
query ProductCatalogSearchCategories($tenantId: UUID!, $locale: String!) {
  catalogCategories(tenantId: $tenantId, locale: $locale) {
    items {
      id
      parentId
      code
      slug
      path
      kind
      name
    }
  }
}`;

type ProductsResponse = {
  adminProductCatalog: {
    total: number;
    page: number;
    perPage: number;
    hasNext: boolean;
    items: ProductListItem[];
  };
};

type ProductResponse = {
  product: ProductDetail | null;
};

type ProductAttributesResponse = {
  productAttributes: {
    items: ProductAttributeSummary[];
  };
};

type CatalogCategoriesResponse = {
  catalogCategories: {
    items: CatalogCategorySummary[];
  };
};

export type ListProductsFilter = {
  page?: number;
  perPage?: number;
  search?: string;
  status?: string | null;
  vendor?: string | null;
  categoryId?: string | null;
  sortBy?: string | null;
  sortDirection?: string | null;
  attributeFilters?: string[] | null;
};

export function normalizeProductStatus(
  status?: string | null
): 'DRAFT' | 'ACTIVE' | 'ARCHIVED' | undefined {
  if (!status) return undefined;
  const s = String(status).trim().toUpperCase();
  if (s === 'ACTIVE' || s === 'PUBLISHED') return 'ACTIVE';
  if (s === 'DRAFT') return 'DRAFT';
  if (s === 'ARCHIVED') return 'ARCHIVED';
  return undefined;
}

export async function listProducts(
  opts: GqlOpts,
  filter: ListProductsFilter = {},
  locale?: string
) {
  if ((!opts.token && !opts.expectedSessionId) || !opts.tenantSlug || !opts.tenantId) {
    throw new Error('Sign in again to manage products.');
  }

  const executor = opts.graphql ?? graphqlRequest;
  const normalizedStatus = normalizeProductStatus(filter.status);
  const pagination = normalizeProductAdminPagination(filter);
  const gqlFilter = {
    page: pagination.page,
    perPage: pagination.perPage,
    search: filter.search?.trim() || undefined,
    status: normalizedStatus,
    vendor: filter.vendor?.trim() || undefined,
    categoryId: filter.categoryId?.trim() || undefined,
    sortBy: filter.sortBy?.trim() || undefined,
    sortDirection: filter.sortDirection?.trim() || undefined,
    attributeFilters: filter.attributeFilters
      ?.map((value) => value.trim())
      .filter(Boolean)
  };

  const data = await executor<
    {
      tenantId: string;
      locale?: string;
      filter: typeof gqlFilter;
    },
    ProductsResponse
  >(
    PRODUCTS_QUERY,
    {
      tenantId: opts.tenantId,
      locale,
      filter: gqlFilter
    },
    opts.token,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId, locale }
  );

  return data.adminProductCatalog;
}

export async function getProduct(opts: GqlOpts, id: string, locale?: string) {
  if ((!opts.token && !opts.expectedSessionId) || !opts.tenantSlug || !opts.tenantId) {
    throw new Error('Sign in again to manage products.');
  }

  const executor = opts.graphql ?? graphqlRequest;
  const data = await executor<
    { tenantId: string; id: string; locale?: string },
    ProductResponse
  >(
    PRODUCT_QUERY,
    { tenantId: opts.tenantId, id, locale },
    opts.token,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId, locale: opts.locale }
  );

  return data.product;
}

export async function listCatalogCategorySearchOptions(
  opts: GqlOpts,
  locale: string
): Promise<ProductCatalogSearchOption[]> {
  if ((!opts.token && !opts.expectedSessionId) || !opts.tenantSlug || !opts.tenantId) {
    return [];
  }

  const executor = opts.graphql ?? graphqlRequest;
  const data = await executor<
    { tenantId: string; locale: string },
    CatalogCategoriesResponse
  >(
    CATALOG_CATEGORIES_QUERY,
    { tenantId: opts.tenantId, locale },
    opts.token,
    opts.tenantSlug,
    { expectedSessionId: opts.expectedSessionId, locale }
  );

  return data.catalogCategories.items
    .filter((category) => category.kind.toLowerCase() === 'structural')
    .map((category) => ({
      value: category.id,
      label: category.path || category.name || category.code
    }));
}

export async function listCatalogAttributeSearchOptions(
  opts: GqlOpts,
  locale: string
): Promise<ProductCatalogSearchOption[]> {
  if ((!opts.token && !opts.expectedSessionId) || !opts.tenantSlug || !opts.tenantId) {
    return [];
  }

  const executor = opts.graphql ?? graphqlRequest;
  const data = await executor<
    { tenantId: string; locale: string },
    ProductAttributesResponse
  >(
    PRODUCT_ATTRIBUTES_QUERY,
    { tenantId: opts.tenantId, locale },
    opts.token,
    opts.tenantSlug,
    { expectedSessionId: opts.expectedSessionId, locale }
  );

  return data.productAttributes.items
    .filter(
      (attribute) =>
        attribute.isFilterable &&
        (attribute.scope === 'product' || attribute.scope === 'both')
    )
    .map((attribute) => ({
      value: attribute.code,
      label: `${attribute.label || attribute.code} (${attribute.code})`
    }));
}

export const ADMIN_PRODUCT_CATALOG_FACETS_QUERY = `
query ProductAdminCatalogFacets($tenantId: UUID!, $locale: String, $filter: AdminProductCatalogFilter, $facetCodes: [String!]!) {
  adminProductCatalogFacets(tenantId: $tenantId, locale: $locale, filter: $filter, facetCodes: $facetCodes) {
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
}`;

type AdminCatalogFacetsResponse = {
  adminProductCatalogFacets?: ProductCatalogFacet[] | null;
};

export async function listAdminCatalogFacets(
  opts: GqlOpts,
  filter: ListProductsFilter,
  facetCodes: string[],
  locale: string
): Promise<ProductCatalogFacet[]> {
  if ((!opts.token && !opts.expectedSessionId) || !opts.tenantSlug || !opts.tenantId) {
    return [];
  }

  const normalizedFacetCodes = [
    ...new Set(facetCodes.map((code) => code.trim()).filter(Boolean))
  ].slice(0, 8);
  if (normalizedFacetCodes.length === 0) {
    return [];
  }

  const gqlFilter = {
    search: filter.search?.trim() || undefined,
    status: normalizeProductStatus(filter.status),
    vendor: filter.vendor?.trim() || undefined,
    categoryId: filter.categoryId?.trim() || undefined,
    sortBy: filter.sortBy?.trim() || undefined,
    sortDirection: filter.sortDirection?.trim() || undefined,
    attributeFilters: filter.attributeFilters
      ?.map((value) => value.trim())
      .filter(Boolean)
  };

  const executor = opts.graphql ?? graphqlRequest;
  const data = await executor<
    {
      tenantId: string;
      locale: string;
      filter: typeof gqlFilter;
      facetCodes: string[];
    },
    AdminCatalogFacetsResponse
  >(
    ADMIN_PRODUCT_CATALOG_FACETS_QUERY,
    {
      tenantId: opts.tenantId,
      locale,
      filter: gqlFilter,
      facetCodes: normalizedFacetCodes
    },
    opts.token,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId, locale }
  );

  return data.adminProductCatalogFacets ?? [];
}

export { ProductRelations } from './pages/product-relations';
export { ProductCatalog } from './pages/product-catalog';
export { ProductEditorWorkspace } from './pages/product-editor-workspace';
export type { ProductSession } from './transport/editor-commands';
export type { ProductMediaLibraryItem } from './components/products/product-media-card';

export type CreateProductPayload = {
  variantAxes?: import('./api/types').VariantAxisDraftInput[];
  variants?: CreateVariantInput[];
  attributeValues?: import('./api/types').ProductAttributeValueBatch[];
  title: string;
  translations?: ProductTranslation[];
  primaryCategoryId?: string | null;
  shippingProfileSlug?: string;
  handle?: string;
  locale?: string;
  description?: string;
  vendor?: string;
  productType?: string;
  sellerId?: string;
  tags?: string[];
  sku?: string;
  barcode?: string;
  compareAtAmount?: string | null;
  inventoryPolicy?: string;
  priceAmount?: string;
  currencyCode?: string;
  inventoryQuantity?: number;
  publish?: boolean;
};

export {
  isProductEditorIntent,
  PRODUCT_EDITOR_INTENT_QUERY_KEY
} from './write-journal';

export const CREATE_PRODUCT_MUTATION = `
mutation ProductAdminCreateProduct($idempotencyKey: String!, $input: CreateProductInput!) {
  createProduct(idempotencyKey: $idempotencyKey, input: $input) {
    id
    revision
  }
}`;

type CreateProductResponse = {
  createProduct: { id: string; revision: number };
};

export async function createProduct(
  opts: GqlOpts,
  payload: CreateProductPayload,
  idempotencyKey: string = crypto.randomUUID()
): Promise<{ id: string; revision: number }> {
  if ((!opts.token && !opts.expectedSessionId) || !opts.tenantSlug || !opts.tenantId) {
    throw new Error('Sign in again to create products.');
  }

  const locale = payload.locale || 'en';
  const handle =
    payload.handle ||
    payload.title
      .toLowerCase()
      .trim()
      .replace(/[^a-z0-9]+/g, '-')
      .replace(/^-|-$/g, '');

  const input = {
    attributeValues: payload.attributeValues ?? [],
    translations: (
      payload.translations ?? [
        {
          locale,
          title: payload.title,
          handle: handle || null,
          description: payload.description || null,
          metaTitle: null,
          metaDescription: null
        }
      ]
    ).map((translation) => ({
      ...translation,
      handle: translation.handle || null,
      description: translation.description || null,
      metaTitle: translation.metaTitle || null,
      metaDescription: translation.metaDescription || null
    })),
    ...(payload.variantAxes !== undefined
      ? { variantAxes: payload.variantAxes }
      : {}),
    variants: payload.variants ?? [
      {
        sku: payload.sku || null,
        barcode: payload.barcode || null,
        shippingProfileSlug: null,
        axisValues: [],
        prices:
          payload.priceAmount !== undefined
            ? [
                {
                  currencyCode: payload.currencyCode || 'USD',
                  amount: parsePriceAmount(payload.priceAmount),
                  compareAtAmount:
                    payload.compareAtAmount == null
                      ? null
                      : parsePriceAmount(payload.compareAtAmount)
                }
              ]
            : [],
        inventoryQuantity: payload.inventoryQuantity ?? 0,
        inventoryPolicy: payload.inventoryPolicy ?? 'deny'
      }
    ],
    sellerId: payload.sellerId || null,
    vendor: payload.vendor || null,
    productType: payload.productType || 'simple',
    shippingProfileSlug: payload.shippingProfileSlug || null,
    primaryCategoryId: payload.primaryCategoryId ?? null,
    tags: payload.tags || [],
    publish: Boolean(payload.publish)
  };

  const executor = opts.graphql ?? graphqlRequest;
  const data = await executor<
    { idempotencyKey: string; input: typeof input },
    CreateProductResponse
  >(
    CREATE_PRODUCT_MUTATION,
    { idempotencyKey, input },
    opts.token,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId, locale: opts.locale }
  );

  return data.createProduct;
}
