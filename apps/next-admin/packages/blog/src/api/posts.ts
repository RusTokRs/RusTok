import { graphqlRequest } from '@/lib/graphql';
import type { RichTextDocument, RichTextView } from '@rustok/richtext';

// ---------- GqlOpts ----------

export interface GqlOpts {
  expectedSessionId?: string | null;
  tenantSlug?: string | null;
  tenantId?: string | null;
  locale?: string;
}

// ---------- Types (matches GraphQL schema, camelCase) ----------

export type BlogPostStatus = 'DRAFT' | 'PUBLISHED' | 'ARCHIVED';

/**
 * Sort columns the owner keyset query indexes. The GraphQL enum (`BlogPostSortField`) and the
 * owner query use exactly these spellings, so the wire contract has a single owner here.
 */
export const BLOG_POST_SORT_FIELDS = [
  'CREATED_AT',
  'UPDATED_AT',
  'PUBLISHED_AT'
] as const;

export type BlogPostSortField = (typeof BLOG_POST_SORT_FIELDS)[number];

/** Sort direction of the owner keyset order (`BlogPostSortOrder`). */
export const BLOG_POST_SORT_ORDERS = ['DESC', 'ASC'] as const;

export type BlogPostSortOrder = (typeof BLOG_POST_SORT_ORDERS)[number];

/** Owner defaults, mirrored so the UI shows the order the list is actually returned in. */
export const DEFAULT_POST_SORT_FIELD: BlogPostSortField = 'CREATED_AT';
export const DEFAULT_POST_SORT_ORDER: BlogPostSortOrder = 'DESC';

/**
 * Narrows an untrusted route value to a sort column the owner accepts.
 *
 * The GraphQL enum rejects an unknown column, and the owner refuses a page whose cursor was
 * issued for a different sort, so a bad query parameter falls back to the default instead of
 * turning into a failed list request.
 */
export function parsePostSortField(
  value: string | undefined
): BlogPostSortField {
  return (
    BLOG_POST_SORT_FIELDS.find((field) => field === value) ??
    DEFAULT_POST_SORT_FIELD
  );
}

/** Narrows an untrusted route value to a sort direction the owner accepts. */
export function parsePostSortOrder(
  value: string | undefined
): BlogPostSortOrder {
  return (
    BLOG_POST_SORT_ORDERS.find((order) => order === value) ??
    DEFAULT_POST_SORT_ORDER
  );
}

export interface PostSummary {
  id: string;
  title: string;
  slug: string | null;
  excerpt: string | null;
  status: BlogPostStatus;
  effectiveLocale: string;
  authorId: string | null;
  /** Author display-name projection of the owner's profile enrichment. */
  authorProfile: { displayName: string } | null;
  createdAt: string;
  publishedAt: string | null;
  scheduledAt: string | null;
  isPinned: boolean;
}

export interface PostResponse {
  id: string;
  requestedLocale: string;
  effectiveLocale: string;
  title: string;
  slug: string | null;
  excerpt: string | null;
  content?: RichTextView | null;
  contentPlainText?: string | null;
  status: BlogPostStatus;
  authorId: string | null;
  categoryId?: string | null;
  categoryName?: string | null;
  channelSlugs?: string[];
  version: number;
  createdAt: string;
  publishedAt: string | null;
  scheduledAt: string | null;
  isPinned: boolean;
  tags: string[];
  featuredImageUrl: string | null;
  seoTitle: string | null;
  seoDescription: string | null;
}

export interface PostListResponse {
  items: PostSummary[];
  /** Present only when another page exists. Lists never count rows. */
  nextCursor: string | null;
}

export interface PostListQuery {
  status?: BlogPostStatus;
  authorId?: string;
  locale?: string;
  /** Case-insensitive substring filter on the post's own slug column. */
  slug?: string;
  /**
   * Case-insensitive substring filter on the locale-resolved translation title.
   * A list filter, not full-text search: it matches the translation the list
   * displays for the requested locale.
   */
  title?: string;
  /** Opaque cursor: `nextCursor` of the previous page. */
  after?: string;
  perPage?: number;
  /** Column of the keyset order. Defaults to `CREATED_AT` on the owner side. */
  sortBy?: BlogPostSortField;
  /** Direction of the keyset order. Defaults to `DESC` on the owner side. */
  sortOrder?: BlogPostSortOrder;
}

export interface CreatePostInput {
  commandId: string;
  locale: string;
  title: string;
  content?: RichTextDocument;
  excerpt?: string;
  slug?: string;
  publish: boolean;
  tags: string[];
  categoryId?: string;
  featuredImageUrl?: string;
  seoTitle?: string;
  seoDescription?: string;
  channelSlugs?: string[];
  scheduledAt?: string;
}

export interface UpdatePostInput {
  commandId: string;
  locale?: string;
  title?: string;
  content?: RichTextDocument;
  excerpt?: string | null;
  slug?: string;
  tags?: string[];
  categoryId?: string | null;
  featuredImageUrl?: string | null;
  seoTitle?: string | null;
  seoDescription?: string | null;
  channelSlugs?: string[];
  version: number;
  scheduledAt?: string | null;
}

// ---------- GraphQL queries & mutations ----------

const POSTS_QUERY = `
query Posts($tenantId: UUID!, $filter: PostsFilter) {
  posts(tenantId: $tenantId, filter: $filter) {
    items {
      id
      title
      slug
      excerpt
      status
      effectiveLocale
      authorId
      authorProfile {
        displayName
      }
      createdAt
      publishedAt
      scheduledAt
      isPinned
    }
    nextCursor
  }
}
`;

const POST_QUERY = `
query Post($tenantId: UUID!, $id: UUID!, $locale: String) {
  post(tenantId: $tenantId, id: $id, locale: $locale) {
    id
    requestedLocale
    effectiveLocale
    title
    slug
    excerpt
    content {
      document
      html
    }
    contentPlainText
    status
    authorId
    categoryId
    categoryName
    channelSlugs
    version
    createdAt
    publishedAt
    scheduledAt
    isPinned
    tags
    featuredImageUrl
    seoTitle
    seoDescription
  }
}
`;

const CREATE_POST_MUTATION = `
mutation CreatePost($tenantId: UUID!, $input: CreatePostInput!) {
  createPost(tenantId: $tenantId, input: $input)
}
`;

const UPDATE_POST_MUTATION = `
mutation UpdatePost($id: UUID!, $tenantId: UUID!, $input: UpdatePostInput!) {
  updatePost(id: $id, tenantId: $tenantId, input: $input)
}
`;

const ARCHIVE_POST_MUTATION = `
mutation ArchivePost($id: UUID!, $tenantId: UUID!) {
  archivePost(id: $id, tenantId: $tenantId)
}
`;

const RESTORE_POST_MUTATION = `
mutation RestorePost($id: UUID!, $tenantId: UUID!) {
  restorePost(id: $id, tenantId: $tenantId)
}
`;

const DELETE_POST_MUTATION = `
mutation DeletePost($id: UUID!, $tenantId: UUID!) {
  deletePost(id: $id, tenantId: $tenantId)
}
`;

const PUBLISH_POST_MUTATION = `
mutation PublishPost($id: UUID!, $tenantId: UUID!) {
  publishPost(id: $id, tenantId: $tenantId)
}
`;

const UNPUBLISH_POST_MUTATION = `
mutation UnpublishPost($id: UUID!, $tenantId: UUID!) {
  unpublishPost(id: $id, tenantId: $tenantId)
}
`;

const PIN_POST_MUTATION = `
mutation PinPost($id: UUID!, $tenantId: UUID!) {
  pinPost(id: $id, tenantId: $tenantId)
}
`;

const UNPIN_POST_MUTATION = `
mutation UnpinPost($id: UUID!, $tenantId: UUID!) {
  unpinPost(id: $id, tenantId: $tenantId)
}
`;

const CREATE_PREVIEW_TOKEN_MUTATION = `
mutation CreatePreviewToken($input: CreatePreviewTokenInput!, $tenantId: UUID!) {
  createPreviewToken(input: $input, tenantId: $tenantId) {
    id
    token
    postId
    expiresAt
    createdAt
  }
}
`;

// ---------- Response types ----------

interface PostsQueryResponse {
  posts: PostListResponse;
}

interface PostQueryResponse {
  post: PostResponse | null;
}

interface CreatePostResponse {
  createPost: string;
}

interface UpdatePostResponse {
  updatePost: boolean;
}

interface ArchivePostResponse {
  archivePost: boolean;
}

interface RestorePostResponse {
  restorePost: boolean;
}

interface DeletePostResponse {
  deletePost: boolean;
}

interface PublishPostResponse {
  publishPost: boolean;
}

interface UnpublishPostResponse {
  unpublishPost: boolean;
}

interface PinPostResponse {
  pinPost: boolean;
}

interface UnpinPostResponse {
  unpinPost: boolean;
}

interface CreatePreviewTokenResponse {
  createPreviewToken: BlogPreviewToken | null;
}

/**
 * Draft preview token. `token` is the plaintext secret — it exists only in the
 * createPreviewToken response and is never retrievable afterwards.
 */
export interface BlogPreviewToken {
  id: string;
  token: string;
  postId: string;
  expiresAt: string;
  createdAt: string;
}

// ---------- API functions ----------

export async function listPosts(
  query: PostListQuery,
  opts: GqlOpts = {}
): Promise<PostListResponse> {
  const filter: Record<string, unknown> = {};
  if (query.status) filter.status = query.status;
  if (query.authorId) filter.authorId = query.authorId;
  if (query.locale) filter.locale = query.locale;
  if (query.slug) filter.slug = query.slug;
  if (query.title) filter.title = query.title;
  if (query.after) filter.after = query.after;
  if (query.perPage) filter.perPage = query.perPage;
  // A cursor is bound to the sort it was issued for; the owner rejects a mismatch, so the
  // caller must drop `after` when it changes either half of the sort.
  if (query.sortBy) filter.sortBy = query.sortBy;
  if (query.sortOrder) filter.sortOrder = query.sortOrder;

  const data = await graphqlRequest<
    { tenantId: string; filter?: Record<string, unknown> },
    PostsQueryResponse
  >(
    POSTS_QUERY,
    {
      tenantId: opts.tenantId!,
      filter: Object.keys(filter).length > 0 ? filter : undefined
    },
    undefined,
    opts.tenantSlug,
    { expectedSessionId: opts.expectedSessionId, locale: opts.locale }
  );
  return data.posts;
}

export async function getPost(
  id: string,
  opts: GqlOpts = {}
): Promise<PostResponse | null> {
  const data = await graphqlRequest<
    { tenantId: string; id: string; locale?: string },
    PostQueryResponse
  >(
    POST_QUERY,
    { tenantId: opts.tenantId!, id, locale: opts.locale },
    undefined,
    opts.tenantSlug,
    { expectedSessionId: opts.expectedSessionId, locale: opts.locale }
  );
  return data.post;
}

export async function createPost(
  input: CreatePostInput,
  opts: GqlOpts = {}
): Promise<string> {
  const data = await graphqlRequest<
    { tenantId: string; input: CreatePostInput },
    CreatePostResponse
  >(
    CREATE_POST_MUTATION,
    { tenantId: opts.tenantId!, input },
    undefined,
    opts.tenantSlug,
    { expectedSessionId: opts.expectedSessionId, locale: opts.locale }
  );
  return data.createPost;
}

export async function updatePost(
  id: string,
  input: UpdatePostInput,
  opts: GqlOpts = {}
): Promise<void> {
  const data = await graphqlRequest<
    { id: string; tenantId: string; input: UpdatePostInput },
    UpdatePostResponse
  >(
    UPDATE_POST_MUTATION,
    { id, tenantId: opts.tenantId!, input },
    undefined,
    opts.tenantSlug,
    { expectedSessionId: opts.expectedSessionId, locale: opts.locale }
  );
  if (!data.updatePost)
    throw new Error('Update post rejected by the Blog owner');
}

export async function deletePost(
  id: string,
  opts: GqlOpts = {}
): Promise<void> {
  const data = await graphqlRequest<
    { id: string; tenantId: string },
    DeletePostResponse
  >(
    DELETE_POST_MUTATION,
    { id, tenantId: opts.tenantId! },
    undefined,
    opts.tenantSlug,
    { expectedSessionId: opts.expectedSessionId, locale: opts.locale }
  );
  if (!data.deletePost)
    throw new Error('deletePost rejected by the Blog owner');
}

export async function publishPost(
  id: string,
  opts: GqlOpts = {}
): Promise<void> {
  const data = await graphqlRequest<
    { id: string; tenantId: string },
    PublishPostResponse
  >(
    PUBLISH_POST_MUTATION,
    { id, tenantId: opts.tenantId! },
    undefined,
    opts.tenantSlug,
    { expectedSessionId: opts.expectedSessionId, locale: opts.locale }
  );
  if (!data.publishPost)
    throw new Error('publishPost rejected by the Blog owner');
}

export async function unpublishPost(
  id: string,
  opts: GqlOpts = {}
): Promise<void> {
  const data = await graphqlRequest<
    { id: string; tenantId: string },
    UnpublishPostResponse
  >(
    UNPUBLISH_POST_MUTATION,
    { id, tenantId: opts.tenantId! },
    undefined,
    opts.tenantSlug,
    { expectedSessionId: opts.expectedSessionId, locale: opts.locale }
  );
  if (!data.unpublishPost)
    throw new Error('unpublishPost rejected by the Blog owner');
}

export async function archivePost(id: string, opts: GqlOpts): Promise<void> {
  const data = await graphqlRequest<
    { id: string; tenantId: string },
    ArchivePostResponse
  >(
    ARCHIVE_POST_MUTATION,
    { id, tenantId: opts.tenantId! },
    undefined,
    opts.tenantSlug,
    { expectedSessionId: opts.expectedSessionId, locale: opts.locale }
  );
  if (!data.archivePost)
    throw new Error('Archive post rejected by the Blog owner');
}

export async function restorePost(id: string, opts: GqlOpts): Promise<void> {
  const data = await graphqlRequest<
    { id: string; tenantId: string },
    RestorePostResponse
  >(
    RESTORE_POST_MUTATION,
    { id, tenantId: opts.tenantId! },
    undefined,
    opts.tenantSlug,
    { expectedSessionId: opts.expectedSessionId, locale: opts.locale }
  );
  if (!data.restorePost)
    throw new Error('Restore post rejected by the Blog owner');
}

/** Pin state is owned by Blog and is independent of the post edit version. */
export async function pinPost(id: string, opts: GqlOpts): Promise<void> {
  const data = await graphqlRequest<
    { id: string; tenantId: string },
    PinPostResponse
  >(
    PIN_POST_MUTATION,
    { id, tenantId: opts.tenantId! },
    undefined,
    opts.tenantSlug,
    { expectedSessionId: opts.expectedSessionId, locale: opts.locale }
  );
  if (!data.pinPost) throw new Error('Pin post rejected by the Blog owner');
}

export async function unpinPost(id: string, opts: GqlOpts): Promise<void> {
  const data = await graphqlRequest<
    { id: string; tenantId: string },
    UnpinPostResponse
  >(
    UNPIN_POST_MUTATION,
    { id, tenantId: opts.tenantId! },
    undefined,
    opts.tenantSlug,
    { expectedSessionId: opts.expectedSessionId, locale: opts.locale }
  );
  if (!data.unpinPost) throw new Error('Unpin post rejected by the Blog owner');
}

/**
 * Mints a draft preview token. The plaintext token is returned by this mutation
 * exactly once — the backend only stores a SHA-256 digest — so the caller must
 * present it to the editor immediately. Tokens are revoked automatically when
 * the post leaves the draft state (publish, schedule, archive).
 */
export async function createPreviewToken(
  input: { postId: string; ttlHours?: number },
  opts: GqlOpts
): Promise<BlogPreviewToken> {
  const data = await graphqlRequest<
    { input: { postId: string; ttlHours?: number }; tenantId: string },
    CreatePreviewTokenResponse
  >(
    CREATE_PREVIEW_TOKEN_MUTATION,
    { input, tenantId: opts.tenantId! },
    undefined,
    opts.tenantSlug,
    { expectedSessionId: opts.expectedSessionId, locale: opts.locale }
  );
  if (!data.createPreviewToken) {
    throw new Error('Create preview token rejected by the Blog owner');
  }
  return data.createPreviewToken;
}
