import { cache } from "react";
import { boundCommentsPage } from '../utils/comments-pagination';
import { boundSearchPage, mapIndexedBlogPost, type IndexedBlogPost } from '../utils/search';
import type { storefrontGraphql } from "@/shared/lib/graphql";
import type { RichTextDocument, RichTextView } from "@rustok/richtext";

export type BlogGraphqlExecutor = typeof storefrontGraphql;

export interface BlogPostAuthorProfile {
  userId: string;
  handle: string;
  displayName: string;
  tags: string[];
  avatarMediaId: string | null;
}

export interface BlogPostSummary {
  id: string;
  effectiveLocale?: string;
  title: string;
  slug: string | null;
  excerpt: string | null;
  featuredImageUrl: string | null;
  authorId: string | null;
  authorProfile?: BlogPostAuthorProfile | null;
  categoryId?: string | null;
  categoryName?: string | null;
  tags: string[];
  publishedAt: string | null;
}

export interface BlogPostListResponse {
  items: BlogPostSummary[];
  /** Opaque cursor for the next page; null when this is the last page. */
  nextCursor: string | null;
}

export interface BlogSearchPage {
  items: BlogPostSummary[];
  total: number;
  page: number;
  pageSize: number;
}

/**
 * Search owns full-text ranking and offset pagination. Blog owns the live
 * publication/channel gate and the projected presentation fields. Never
 * post-filter a keyset page of publicBlogPosts for q: doing so loses matches
 * on later pages and returns incorrect counts.
 */
export async function searchPublishedPosts(
  graphql: BlogGraphqlExecutor,
  tenantSlug: string | null,
  query: string,
  locale: string,
  page: number,
  pageSize: number,
  categoryId?: string,
  tag?: string,
): Promise<BlogSearchPage> {
  const safePageSize = Number.isFinite(pageSize) ? Math.max(1, Math.min(50, Math.trunc(pageSize))) : 9;
  const safePage = boundSearchPage(page);
  const input = {
    query,
    locale,
    entityTypes: ["blog_post"],
    sourceModules: ["blog"],
    statuses: ["published"],
    categoryIds: categoryId ? [categoryId] : undefined,
    tag: tag || undefined,
    limit: safePageSize,
    offset: (safePage - 1) * safePageSize,
  };
  const response = await graphql<{
    storefrontSearch: { total: number; items: IndexedBlogPost[] };
  }, { input: typeof input }>({
    query: `
      query BlogFullTextSearch($input: SearchPreviewInput!) {
        storefrontSearch(input: $input) {
          total
          items { id entityType sourceModule title locale payload }
        }
      }
    `,
    variables: { input },
    tenant: tenantSlug ?? undefined,
  });
  if (response.errors?.length || !response.data) {
    throw new Error(response.errors?.[0]?.message ?? "Blog Search payload is missing");
  }
  const items = response.data.storefrontSearch.items.map(mapIndexedBlogPost);
  return {
    items,
    total: response.data.storefrontSearch.total,
    page: safePage,
    pageSize: safePageSize,
  };
}

export interface BlogPublicComment {
  id: string;
  effectiveLocale: string;
  authorId: string | null;
  contentPreview: string;
  parentCommentId: string | null;
  createdAt: string;
}

export interface BlogPostDetail extends BlogPostSummary {
  effectiveLocale: string;
  version: number;
  seoTitle: string | null;
  seoDescription: string | null;
  updatedAt: string;
  content: RichTextView;
  contentPlainText: string;
  publicComments: {
    availability: "AVAILABLE" | "DISABLED" | "READ_ONLY" | "UNAVAILABLE" | "TIMEOUT";
    cachedSnapshot: boolean;
    items: BlogPublicComment[];
    total: number;
  };
}

/**
 * Draft post resolved through a preview token. Shape matches BlogPostDetail
 * minus the comment snapshot — a preview is a content review surface, and the
 * public comment thread only exists for published posts.
 */
export interface BlogPreviewPostDetail extends Omit<BlogPostDetail, "publicComments"> {
  status: "DRAFT" | "PUBLISHED" | "ARCHIVED";
}

export interface BlogCommentDetail {
  id: string;
  requestedLocale: string;
  effectiveLocale: string;
  postId: string;
  authorId: string | null;
  content: RichTextView;
  contentPlainText: string;
  status: string;
  parentCommentId: string | null;
  createdAt: string;
  updatedAt: string;
}

type PostsQueryResponse = {
  posts: {
    items: Array<{
      id: string;
      effectiveLocale: string;
      title: string;
      slug: string | null;
      excerpt: string | null;
      featuredImageUrl: string | null;
      authorId: string | null;
      authorProfile?: BlogPostAuthorProfile | null;
      categoryId?: string | null;
      categoryName?: string | null;
      tags: string[];
      publishedAt: string | null;
    }>;
    nextCursor?: string | null;
  };
};

const PUBLISHED_POSTS_QUERY = `
  query PublishedPosts($tenantId: UUID!, $filter: PublicPostsFilter) {
    posts: publicBlogPosts(tenantId: $tenantId, filter: $filter) {
      items {
        id title slug excerpt featuredImageUrl authorId categoryId categoryName tags publishedAt effectiveLocale
        authorProfile {
          userId handle displayName tags avatarMediaId
        }
      }
      nextCursor
    }
  }
`;

const PUBLISHED_POST_QUERY = `
  query PublishedPost($tenantId: UUID!, $slug: String!, $locale: String, $commentsPage: Int, $commentsPerPage: Int) {
    postBySlug(tenantId: $tenantId, slug: $slug, locale: $locale) {
      id title slug excerpt featuredImageUrl authorId categoryId categoryName tags publishedAt effectiveLocale version
      seoTitle seoDescription updatedAt
      authorProfile {
        userId handle displayName tags avatarMediaId
      }
      content { document html }
      contentPlainText
      publicComments(locale: $locale, page: $commentsPage, perPage: $commentsPerPage) {
        availability cachedSnapshot total
        items { id effectiveLocale authorId contentPreview parentCommentId createdAt }
      }
    }
  }
`;

const CREATE_BLOG_COMMENT_MUTATION = `
  mutation CreateBlogComment($tenantId: UUID!, $postId: UUID!, $input: CreateBlogCommentInput!) {
    createBlogComment(tenantId: $tenantId, postId: $postId, input: $input) {
      id requestedLocale effectiveLocale postId authorId
      content { document html }
      contentPlainText status parentCommentId createdAt updatedAt
    }
  }
`;

const POST_BY_PREVIEW_TOKEN_QUERY = `
  query PostByPreviewToken($token: String!, $locale: String) {
    postByPreviewToken(token: $token, locale: $locale) {
      id title slug excerpt featuredImageUrl authorId categoryId categoryName tags publishedAt effectiveLocale version
      status seoTitle seoDescription updatedAt
      authorProfile {
        userId handle displayName tags avatarMediaId
      }
      content { document html }
      contentPlainText
    }
  }
`;

export async function fetchPublishedPosts(
  graphql: BlogGraphqlExecutor,
  tenantId: string,
  tenantSlug: string | null,
  after: string | null = null,
  perPage = 6,
  tag?: string,
  categoryId?: string,
  locale?: string,
): Promise<BlogPostListResponse> {
  const filter: {
    perPage: number;
    after?: string;
    tag?: string;
    categoryId?: string;
    locale?: string;
  } = { perPage };
  if (after) filter.after = after;
  if (tag) filter.tag = tag;
  if (categoryId) filter.categoryId = categoryId;
  // Requested locale drives the read; the backend applies the canonical
  // fallback chain (requested -> tenant default -> first available).
  if (locale) filter.locale = locale;

  const response = await graphql<PostsQueryResponse, {
    tenantId: string;
    filter: typeof filter;
  }>({
    query: PUBLISHED_POSTS_QUERY,
    variables: { tenantId, filter },
    tenant: tenantSlug ?? undefined,
  });

  if (response.errors?.length || !response.data) {
    throw new Error(response.errors?.[0]?.message ?? "Blog posts payload is missing");
  }

  return {
    items: response.data.posts.items,
    nextCursor: response.data.posts.nextCursor ?? null,
  };
}

const fetchPublishedPostUncached = async (
  graphql: BlogGraphqlExecutor,
  tenantId: string,
  tenantSlug: string | null,
  slug: string,
  locale: string,
  commentsPage: number,
  commentsPerPage: number,
): Promise<BlogPostDetail | null> => {
  const response = await graphql<{ postBySlug: BlogPostDetail | null }, {
    tenantId: string;
    slug: string;
    locale: string;
    commentsPage: number;
    commentsPerPage: number;
  }>({
    query: PUBLISHED_POST_QUERY,
    variables: { tenantId, slug, locale, commentsPage, commentsPerPage },
    tenant: tenantSlug ?? undefined,
  });
  if (response.errors?.length || !response.data) {
    throw new Error(response.errors?.[0]?.message ?? "Blog post payload is missing");
  }
  return response.data.postBySlug;
};

const cachedFetchPublishedPost = cache(fetchPublishedPostUncached);

export async function fetchPublishedPost(
  graphql: BlogGraphqlExecutor,
  tenantId: string,
  tenantSlug: string | null,
  slug: string,
  locale: string,
  commentsPage = 1,
  commentsPerPage = 20,
): Promise<BlogPostDetail | null> {
  return cachedFetchPublishedPost(
    graphql,
    tenantId,
    tenantSlug,
    slug,
    locale,
    boundCommentsPage(commentsPage),
    commentsPerPage,
  );
}

/**
 * Resolves a draft post through a preview token (see the Blog module's
 * draft-preview-tokens design). Unauthenticated by design: the token itself is
 * the capability, the tenant still comes from the storefront tenant header.
 * Returns null for an expired, revoked or unknown token — the backend
 * deliberately does not distinguish these cases.
 */
export async function fetchPostByPreviewToken(
  graphql: BlogGraphqlExecutor,
  tenantSlug: string | null,
  token: string,
  locale: string
): Promise<BlogPreviewPostDetail | null> {
  const response = await graphql<{ postByPreviewToken: BlogPreviewPostDetail | null }, {
    token: string;
    locale: string;
  }>({
    query: POST_BY_PREVIEW_TOKEN_QUERY,
    variables: { token, locale },
    tenant: tenantSlug ?? undefined,
  });
  if (response.errors?.length || !response.data) {
    throw new Error(
      response.errors?.[0]?.message ?? "Blog preview payload is missing"
    );
  }
  return response.data.postByPreviewToken;
}

export async function createBlogComment(
  graphql: BlogGraphqlExecutor,
  tenantId: string,
  tenantSlug: string,
  token: string,
  postId: string,
  locale: string,
  content: RichTextDocument,
  commandId: string,
  parentCommentId?: string | null,
): Promise<BlogCommentDetail> {
  const response = await graphql<{ createBlogComment: BlogCommentDetail }, {
    tenantId: string;
    postId: string;
    input: {
      commandId: string;
      locale: string;
      content: RichTextDocument;
      parentCommentId?: string | null;
    };
  }>({
    query: CREATE_BLOG_COMMENT_MUTATION,
    variables: {
      tenantId,
      postId,
      input: {
        commandId,
        locale,
        content,
        parentCommentId: parentCommentId ?? null,
      },
    },
    token,
    tenant: tenantSlug,
  });
  if (response.errors?.length || !response.data) {
    throw new Error(response.errors?.[0]?.message ?? "Comment payload is missing");
  }
  return response.data.createBlogComment;
}

export type BlogRssPost = Pick<BlogPostSummary,
  "title" | "slug" | "excerpt" | "categoryName" | "tags" | "publishedAt"
>;

export async function fetchBlogRssPosts(
  graphql: BlogGraphqlExecutor,
  tenantId: string,
  tenantSlug: string | null,
  locale: string,
): Promise<BlogRssPost[]> {
  const response = await graphql<{
    storefrontBlogRssPosts: BlogRssPost[];
  }, { tenantId: string; locale: string }>({
    query: `
      query BlogRssPosts($tenantId: UUID!, $locale: String!) {
        storefrontBlogRssPosts(tenantId: $tenantId, locale: $locale) {
          title slug excerpt categoryName tags publishedAt
        }
      }
    `,
    variables: { tenantId, locale },
    tenant: tenantSlug ?? undefined,
  });
  const posts = response.data?.storefrontBlogRssPosts;
  if (response.errors?.length || !Array.isArray(posts)) {
    throw new Error(response.errors?.[0]?.message ?? "Blog RSS payload is missing");
  }
  return posts;
}

export interface BlogEditorialPost extends Omit<BlogPostSummary, "authorProfile"> {
  authorProfile?: Pick<BlogPostAuthorProfile, "displayName"> | null;
}

export interface BlogEditorialFeed {
  featured: BlogEditorialPost | null;
  latest: BlogEditorialPost[];
}

export async function fetchBlogEditorialFeed(
  graphql: BlogGraphqlExecutor,
  tenantSlug: string,
  locale: string,
  featuredPinnedOnly: boolean | null,
  featuredSlug: string | null,
  includeLatest: boolean,
  latestCategoryId: string | null = null,
  latestTag?: string,
): Promise<BlogEditorialFeed> {
  const hasTag = includeLatest && latestTag !== undefined;
  const response = await graphql<{
    storefrontBlogEditorialFeed: BlogEditorialFeed;
  }, { locale: string; featuredPinnedOnly: boolean | null; featuredSlug: string | null; includeLatest: boolean; latestCategoryId: string | null; latestTag?: string }>({
    query: `
      query BlogStorefrontEditorialFeed($locale: String!, $featuredPinnedOnly: Boolean, $featuredSlug: String, $includeLatest: Boolean!, $latestCategoryId: String${hasTag ? ", $latestTag: String" : ""}) {
        storefrontBlogEditorialFeed(locale: $locale, featuredPinnedOnly: $featuredPinnedOnly, featuredSlug: $featuredSlug, includeLatest: $includeLatest, latestCategoryId: $latestCategoryId${hasTag ? ", latestTag: $latestTag" : ""}) {
          featured { ...EditorialPost }
          latest { ...EditorialPost }
        }
      }
      fragment EditorialPost on GqlPostListItem {
        id title slug excerpt featuredImageUrl authorId categoryId categoryName tags publishedAt effectiveLocale
        authorProfile { displayName }
      }
    `,
    variables: { locale, featuredPinnedOnly, featuredSlug, includeLatest, latestCategoryId,
      ...(hasTag && latestTag !== undefined ? { latestTag } : {}) },
    tenant: tenantSlug,
  });
  const feed = response.data?.storefrontBlogEditorialFeed;
  if (response.errors?.length || !feed || !Array.isArray(feed.latest)) {
    throw new Error(response.errors?.[0]?.message ?? "Blog editorial feed is unavailable");
  }
  return feed;
}

export interface BlogCategoryDirectoryEntry {
  id: string;
  name: string;
  effectiveLocale: string;
}

/** The Blog owner supplies the bounded public directory in hierarchy order. */
export async function fetchBlogCategoryDirectory(
  graphql: BlogGraphqlExecutor,
  tenantSlug: string,
  locale: string,
  rootOnly = false,
  publishedOnly = false,
): Promise<BlogCategoryDirectoryEntry[]> {
  const response = await graphql<{
    storefrontBlogCategoryDirectory: BlogCategoryDirectoryEntry[];
  }, { locale: string }>({
    // Omit unused filters so existing pages remain compatible with older servers.
    query: `
      query ${rootOnly ? "BlogStorefrontRootCategories" : "BlogStorefrontCategoryDirectory"}($locale: String!) {
        storefrontBlogCategoryDirectory(
          locale: $locale${rootOnly ? ", rootOnly: true" : ""}${publishedOnly ? ", publishedOnly: true" : ""}
        ) { id name effectiveLocale }
      }
    `,
    variables: { locale },
    tenant: tenantSlug,
  });
  const directory = response.data?.storefrontBlogCategoryDirectory;
  if (response.errors?.length || !Array.isArray(directory)) {
    throw new Error(response.errors?.[0]?.message ?? "Blog category directory is unavailable");
  }
  return directory;
}

export interface BlogCategorySummary {
  id: string;
  name: string;
  slug: string;
  description: string | null;
}

const BLOG_CATEGORIES_QUERY = `
  query BlogCategories($tenantId: UUID, $filter: BlogCategoriesFilter) {
    blogCategories(tenantId: $tenantId, filter: $filter) {
      items {
        id name slug description
      }
      total
    }
  }
`;

/** Load the full category dictionary, not just the first GraphQL page. */
export async function fetchBlogCategories(
  graphql: BlogGraphqlExecutor,
  tenantId?: string | null,
  tenantSlug?: string | null,
  locale?: string,
): Promise<BlogCategorySummary[]> {
  const items: BlogCategorySummary[] = [];
  const pageSize = 100;
  for (let page = 1; ; page += 1) {
    const response = await graphql<{
      blogCategories: { items: BlogCategorySummary[]; total: number };
    }, {
      tenantId?: string | null;
      filter: { locale?: string; page: number; perPage: number };
    }>({
      query: BLOG_CATEGORIES_QUERY,
      variables: {
        tenantId,
        filter: { locale, page, perPage: pageSize },
      },
      tenant: tenantSlug ?? undefined,
    });
    if (response.errors?.length || !response.data) {
      throw new Error(response.errors?.[0]?.message ?? "Blog categories payload is missing");
    }

    const batch = response.data.blogCategories;
    items.push(...batch.items);
    if (items.length >= batch.total) return items;
    // Do not spin forever on a broken or inconsistent server pagination response.
    if (batch.items.length === 0) {
      throw new Error("Blog category pagination returned an incomplete result");
    }
  }
}

export interface BlogTagDirectoryEntry {
  id: string;
  name: string;
  slug: string;
  effectiveLocale: string;
}

export async function fetchBlogTagDirectory(
  graphql: BlogGraphqlExecutor,
  tenantSlug: string,
  locale: string,
): Promise<BlogTagDirectoryEntry[]> {
  const response = await graphql<{
    storefrontBlogTagDirectory: BlogTagDirectoryEntry[];
  }, { locale: string }>({
    query: `
      query BlogStorefrontTagDirectory($locale: String!) {
        storefrontBlogTagDirectory(locale: $locale) { id name slug effectiveLocale }
      }
    `,
    variables: { locale },
    tenant: tenantSlug,
  });
  const directory = response.data?.storefrontBlogTagDirectory;
  if (response.errors?.length || !Array.isArray(directory)) {
    throw new Error(response.errors?.[0]?.message ?? "Blog tag directory is unavailable");
  }
  return directory;
}

/** Public taxonomy tags are not limited to the current post page. */
export async function fetchBlogTags(
  graphql: BlogGraphqlExecutor,
  tenantId?: string | null,
  tenantSlug?: string | null,
  locale?: string,
): Promise<string[]> {
  const query = `
    query BlogTags($tenantId: UUID, $filter: BlogTagsFilter) {
      blogTags(tenantId: $tenantId, filter: $filter) {
        items { name }
        total
      }
    }
  `;
  const names = new Set<string>();
  const pageSize = 100;
  for (let page = 1; ; page += 1) {
    const response = await graphql<{
      blogTags: { items: Array<{ name: string }>; total: number };
    }, {
      tenantId?: string | null;
      filter: { locale?: string; page: number; perPage: number };
    }>({
      query,
      variables: { tenantId, filter: { locale, page, perPage: pageSize } },
      tenant: tenantSlug ?? undefined,
    });
    if (response.errors?.length || !response.data) {
      throw new Error(response.errors?.[0]?.message ?? "Blog tags payload is missing");
    }
    const batch = response.data.blogTags;
    for (const item of batch.items) names.add(item.name);
    // Page boundaries are defined by the Blog taxonomy owner, independently of
    // duplicate localized labels or orphaned derived usage rows.
    if (page * pageSize >= batch.total) return [...names];
    if (batch.items.length === 0) {
      throw new Error("Blog tag pagination returned an incomplete result");
    }
  }
}
