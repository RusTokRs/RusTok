/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 */

import { graphqlRequest, type GqlOpts } from '@/lib/graphql';
import { brandLogoInput } from './brand-logo';
import {
  requireOwnerResult,
  requireOwnerWriteConfirmation
} from '@/shared/api/owner-write-confirmation';
import type {
  BrandSummary,
  BrandFilterInput,
  BrandListResponse,
  CreateBrandPayload,
  UpdateBrandPayload
} from './types';

const BRANDS_QUERY = `
query ProductAdminBrands(
  $page: Int
  $perPage: Int
  $search: String
  $isActive: Boolean
  $categoryId: UUID
  $locale: String
) {
  brands(
    page: $page
    perPage: $perPage
    locale: $locale
    filter: {
      search: $search
      isActive: $isActive
      categoryId: $categoryId
    }
  ) {
    total
    page
    perPage
    items {
      id
      tenantId
      slug
      name
      description
      websiteUrl
      logoMediaId
      isActive
      createdAt
      updatedAt
    }
  }
}`;

const CATEGORY_BRANDS_QUERY = `
query ProductAdminCategoryBrands($categoryId: UUID!, $locale: String) {
  categoryBrands(categoryId: $categoryId, locale: $locale) {
    id
    tenantId
    slug
    name
    description
    websiteUrl
    logoMediaId
    isActive
    createdAt
    updatedAt
  }
}`;

const CREATE_BRAND_MUTATION = `
mutation ProductAdminCreateBrand($input: CreateBrandInputGql!) {
  createBrand(input: $input) {
    id
    tenantId
    slug
    name
    description
    websiteUrl
    logoMediaId
    isActive
    createdAt
    updatedAt
  }
}`;

const UPDATE_BRAND_MUTATION = `
mutation ProductAdminUpdateBrand($id: UUID!, $input: UpdateBrandInputGql!) {
  updateBrand(id: $id, input: $input) {
    id
    tenantId
    slug
    name
    description
    websiteUrl
    logoMediaId
    isActive
    createdAt
    updatedAt
  }
}`;

const DELETE_BRAND_MUTATION = `
mutation ProductAdminDeleteBrand($id: UUID!) {
  deleteBrand(id: $id)
}`;

export async function listBrands(
  opts: GqlOpts,
  filter?: BrandFilterInput,
  locale?: string
): Promise<BrandListResponse> {
  const executor = opts.graphql ?? graphqlRequest;
  const data = await executor<
    Record<string, unknown>,
    { brands: BrandListResponse }
  >(
    BRANDS_QUERY,
    {
      page: filter?.page ?? 1,
      perPage: filter?.perPage ?? 50,
      search: filter?.search || null,
      isActive: filter?.isActive ?? null,
      categoryId: filter?.categoryId || null,
      locale: locale || opts.locale || 'en'
    },
    opts.token,
    opts.tenantSlug,
    {
      tenantId: opts.tenantId,
      expectedSessionId: opts.expectedSessionId,
      locale: locale || opts.locale
    }
  );

  return data.brands;
}

export async function listCategoryBrands(
  opts: GqlOpts,
  categoryId: string,
  locale?: string
): Promise<BrandSummary[]> {
  const executor = opts.graphql ?? graphqlRequest;
  const data = await executor<
    Record<string, unknown>,
    { categoryBrands: BrandSummary[] }
  >(
    CATEGORY_BRANDS_QUERY,
    {
      categoryId,
      locale: locale || opts.locale || 'en'
    },
    opts.token,
    opts.tenantSlug,
    {
      tenantId: opts.tenantId,
      expectedSessionId: opts.expectedSessionId,
      locale: locale || opts.locale
    }
  );

  return data.categoryBrands;
}

export async function createBrand(
  opts: GqlOpts,
  input: CreateBrandPayload
): Promise<BrandSummary> {
  const executor = opts.graphql ?? graphqlRequest;
  const data = await executor<
    Record<string, unknown>,
    { createBrand: BrandSummary }
  >(
    CREATE_BRAND_MUTATION,
    {
      input: {
        slug: input.slug,
        name: input.name,
        description: input.description || null,
        websiteUrl: input.websiteUrl || null,
        ...brandLogoInput(input.logoMediaId),
        isActive: input.isActive ?? true
      }
    },
    opts.token,
    opts.tenantSlug,
    {
      tenantId: opts.tenantId,
      expectedSessionId: opts.expectedSessionId,
      locale: opts.locale
    }
  );

  return requireOwnerResult(data.createBrand, 'Brand creation');
}

export async function updateBrand(
  opts: GqlOpts,
  id: string,
  input: UpdateBrandPayload
): Promise<BrandSummary> {
  const executor = opts.graphql ?? graphqlRequest;
  const data = await executor<
    Record<string, unknown>,
    { updateBrand: BrandSummary }
  >(
    UPDATE_BRAND_MUTATION,
    {
      id,
      input: {
        slug: input.slug || null,
        name: input.name || null,
        description: input.description || null,
        websiteUrl: input.websiteUrl || null,
        ...brandLogoInput(input.logoMediaId),
        isActive: input.isActive ?? null
      }
    },
    opts.token,
    opts.tenantSlug,
    {
      tenantId: opts.tenantId,
      expectedSessionId: opts.expectedSessionId,
      locale: opts.locale
    }
  );

  return requireOwnerResult(data.updateBrand, 'Brand update');
}

export async function deleteBrand(opts: GqlOpts, id: string): Promise<boolean> {
  const executor = opts.graphql ?? graphqlRequest;
  const data = await executor<
    Record<string, unknown>,
    { deleteBrand: boolean }
  >(DELETE_BRAND_MUTATION, { id }, opts.token, opts.tenantSlug, {
    tenantId: opts.tenantId,
    expectedSessionId: opts.expectedSessionId,
    locale: opts.locale
  });

  return requireOwnerWriteConfirmation(data.deleteBrand, 'Brand deletion');
}
