import { graphqlRequest } from '@/lib/graphql';
import type { GqlOpts } from './posts';
export type { GqlOpts } from './posts';

// ---------- Types (matches GraphQL schema) ----------

export interface BlogCategory {
  id: string;
  locale: string;
  effectiveLocale: string;
  name: string;
  slug: string;
  description: string | null;
  parentId: string | null;
  /** Canonical sibling position owned by the Taxonomy Category projection. */
  position: number;
  createdAt: string;
  /** Absent when the list projection has no update timestamp. */
  updatedAt: string | null;
}

export interface BlogCategoryListResponse {
  items: BlogCategory[];
  total: number;
}

export interface BlogCategoriesFilter {
  locale?: string;
  page?: number;
  perPage?: number;
}

export interface CreateBlogCategoryInput {
  locale: string;
  name: string;
  slug?: string;
  description?: string;
  parentId?: string;
  /** Canonical sibling position; the owner clamps it to the sibling count. */
  position?: number;
}

export interface UpdateBlogCategoryInput {
  locale?: string;
  name?: string;
  slug?: string;
  description?: string | null;
}

export interface BlogTag {
  id: string;
  name: string;
  slug: string;
  /** Maintained usage counter of the Blog tag projection. */
  useCount: number;
}

export interface BlogTagListResponse {
  items: BlogTag[];
  total: number;
}

export interface BlogTagsFilter {
  locale?: string;
  page?: number;
  perPage?: number;
}

// ---------- GraphQL queries & mutations ----------

export const BLOG_CATEGORIES_QUERY = `
query BlogCategories($tenantId: UUID, $filter: BlogCategoriesFilter) {
  blogCategories(tenantId: $tenantId, filter: $filter) {
    items {
      id
      locale
      effectiveLocale
      name
      slug
      description
      parentId
      position
      createdAt
      updatedAt
    }
    total
  }
}
`;

export const BLOG_CATEGORY_QUERY = `
query BlogCategory($tenantId: UUID, $id: UUID!) {
  blogCategory(tenantId: $tenantId, id: $id) {
    id
    locale
    effectiveLocale
    name
    slug
    description
    parentId
    position
    createdAt
    updatedAt
  }
}
`;

export const CREATE_BLOG_CATEGORY_MUTATION = `
mutation CreateBlogCategory($tenantId: UUID, $input: CreateBlogCategoryInput!) {
  createBlogCategory(tenantId: $tenantId, input: $input)
}
`;

export const UPDATE_BLOG_CATEGORY_MUTATION = `
mutation UpdateBlogCategory($id: UUID!, $tenantId: UUID, $input: UpdateBlogCategoryInput!) {
  updateBlogCategory(id: $id, tenantId: $tenantId, input: $input) {
    id locale effectiveLocale name slug description parentId position createdAt updatedAt
  }
}
`;

export const DELETE_BLOG_CATEGORY_MUTATION = `
mutation DeleteBlogCategory($id: UUID!, $tenantId: UUID) {
  deleteBlogCategory(id: $id, tenantId: $tenantId)
}
`;

export const BLOG_TAGS_QUERY = `
query BlogTags($tenantId: UUID, $filter: BlogTagsFilter) {
  blogTags(tenantId: $tenantId, filter: $filter) {
    items {
      id
      name
      slug
      useCount
    }
    total
  }
}
`;

// ---------- Response types ----------

interface BlogCategoriesQueryResponse {
  blogCategories: BlogCategoryListResponse;
}

interface BlogCategoryQueryResponse {
  blogCategory: BlogCategory | null;
}

interface CreateBlogCategoryResponse {
  createBlogCategory: string;
}

interface UpdateBlogCategoryResponse {
  updateBlogCategory: BlogCategory;
}

interface DeleteBlogCategoryResponse {
  deleteBlogCategory: boolean;
}

interface BlogTagsQueryResponse {
  blogTags: BlogTagListResponse;
}

// ---------- API functions ----------

export async function listBlogCategories(
  filter: BlogCategoriesFilter = {},
  opts: GqlOpts = {}
): Promise<BlogCategoryListResponse> {
  const data = await graphqlRequest<
    { tenantId?: string | null; filter?: BlogCategoriesFilter },
    BlogCategoriesQueryResponse
  >(
    BLOG_CATEGORIES_QUERY,
    {
      tenantId: opts.tenantId,
      filter: Object.keys(filter).length > 0 ? filter : undefined
    },
    undefined,
    opts.tenantSlug,
    { expectedSessionId: opts.expectedSessionId, locale: opts.locale }
  );
  return data.blogCategories;
}

/** Load every page; a single Blog Categories query is limited to 100 entries. */
export async function listAllBlogCategories(
  filter: Omit<BlogCategoriesFilter, 'page' | 'perPage'> = {},
  opts: GqlOpts = {}
): Promise<BlogCategory[]> {
  const items: BlogCategory[] = [];
  for (let page = 1; ; page += 1) {
    const result = await listBlogCategories(
      { ...filter, page, perPage: 100 },
      opts
    );
    items.push(...result.items);
    if (items.length >= result.total) return items;
    if (result.items.length === 0) {
      throw new Error('Blog category pagination returned an incomplete result');
    }
  }
}

export async function getBlogCategory(
  id: string,
  opts: GqlOpts = {}
): Promise<BlogCategory | null> {
  const data = await graphqlRequest<
    { tenantId?: string | null; id: string },
    BlogCategoryQueryResponse
  >(
    BLOG_CATEGORY_QUERY,
    { tenantId: opts.tenantId, id },
    undefined,
    opts.tenantSlug,
    { expectedSessionId: opts.expectedSessionId, locale: opts.locale }
  );
  return data.blogCategory;
}

export async function createBlogCategory(
  input: CreateBlogCategoryInput,
  opts: GqlOpts = {}
): Promise<string> {
  const data = await graphqlRequest<
    { tenantId?: string | null; input: CreateBlogCategoryInput },
    CreateBlogCategoryResponse
  >(
    CREATE_BLOG_CATEGORY_MUTATION,
    { tenantId: opts.tenantId, input },
    undefined,
    opts.tenantSlug,
    { expectedSessionId: opts.expectedSessionId, locale: opts.locale }
  );
  return data.createBlogCategory;
}

export async function updateBlogCategory(
  id: string,
  input: UpdateBlogCategoryInput,
  opts: GqlOpts = {}
): Promise<BlogCategory> {
  const data = await graphqlRequest<
    { id: string; tenantId?: string | null; input: UpdateBlogCategoryInput },
    UpdateBlogCategoryResponse
  >(
    UPDATE_BLOG_CATEGORY_MUTATION,
    { id, tenantId: opts.tenantId, input },
    undefined,
    opts.tenantSlug,
    { expectedSessionId: opts.expectedSessionId, locale: opts.locale }
  );
  return data.updateBlogCategory;
}

export async function deleteBlogCategory(
  id: string,
  opts: GqlOpts = {}
): Promise<boolean> {
  const data = await graphqlRequest<
    { id: string; tenantId?: string | null },
    DeleteBlogCategoryResponse
  >(
    DELETE_BLOG_CATEGORY_MUTATION,
    { id, tenantId: opts.tenantId },
    undefined,
    opts.tenantSlug,
    { expectedSessionId: opts.expectedSessionId, locale: opts.locale }
  );
  if (!data.deleteBlogCategory)
    throw new Error('Category delete rejected by the owner');
  return data.deleteBlogCategory;
}

export async function listBlogTags(
  filter: BlogTagsFilter = {},
  opts: GqlOpts = {}
): Promise<BlogTagListResponse> {
  const data = await graphqlRequest<
    { tenantId?: string | null; filter?: BlogTagsFilter },
    BlogTagsQueryResponse
  >(
    BLOG_TAGS_QUERY,
    {
      tenantId: opts.tenantId,
      filter: Object.keys(filter).length > 0 ? filter : undefined
    },
    undefined,
    opts.tenantSlug,
    { expectedSessionId: opts.expectedSessionId, locale: opts.locale }
  );
  return data.blogTags;
}
