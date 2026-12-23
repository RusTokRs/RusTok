import { storefrontGraphql, type GraphqlResponse } from "@/shared/lib/graphql";
import { getRichTextProfile, validateRichTextDocument, type RichTextDocument, type RichTextView } from "@rustok/richtext";
import { collectForumCategoryPages, readForumCategoryConnection, type ForumCategoryConnection } from './category-pages';

export interface ForumCategoryListItem {
  id: string;
  effectiveLocale: string;
  name: string;
  slug: string;
  description: string | null;
  icon: string | null;
  color: string | null;
  imageUrl?: string | null;
  coverUrl?: string | null;
  parentId?: string | null;
  topicCount: number;
  replyCount: number;
}

export interface ForumTopicListItem {
  id: string;
  coverUrl?: string | null;
  effectiveLocale: string;
  categoryId: string;
  authorId: string | null;
  title: string;
  slug: string;
  status: string;
  tagTerms: Array<{ id: string; name: string }>;
  isPinned: boolean;
  isLocked: boolean;
  replyCount: number;
  createdAt: string;
  isUnread?: boolean;
  unreadCount?: number;
  solutionReplyId?: string | null;
  voteScore?: number;
}

export interface ForumSavedQuoteReference {
  targetKind: "topic" | "reply";
  targetId: string;
  revisionId: string;
  locale: string;
}

export interface ForumTopicDetail {
  id: string;
  coverUrl?: string | null;
  quoteRevisionId: string | null;
  savedQuotes: ForumSavedQuoteReference[];
  effectiveLocale: string;
  availableLocales: string[];
  categoryId: string;
  authorId: string | null;
  title: string;
  slug: string;
  body: RichTextView;
  bodyPlainText: string;
  status: string;
  solutionReplyId: string | null;
  canManageSolution?: boolean;
  canManageCover?: boolean;
  tagTerms: Array<{ id: string; name: string }>;
  isPinned: boolean;
  isLocked: boolean;
  replyCount: number;
  createdAt: string;
  updatedAt: string;
}

export interface ForumReplyDetail {
  id: string;
  quoteRevisionId: string | null;
  savedQuotes: ForumSavedQuoteReference[];
  effectiveLocale: string;
  topicId: string;
  authorId: string | null;
  content: RichTextView;
  contentPlainText: string;
  status: string;
  parentReplyId: string | null;
  isSolution: boolean;
  createdAt: string;
  updatedAt: string;
}

export interface ForumAuthorProfile {
  userId: string;
  handle: string;
  displayName: string;
  tags: string[];
  avatarMediaId: string | null;
  preferredLocale?: string | null;
}

export interface ForumUserStats {
  topicCount: number;
  replyCount: number;
  solutionCount: number;
}

export interface ForumMemberCard {
  userId: string;
  profile: ForumAuthorProfile;
  forumStats: ForumUserStats;
  avatarUrl?: string | null;
}

export interface ForumQuoteReference {
  targetKind: "TOPIC" | "REPLY";
  targetId: string;
  revisionId: number;
  authorHandle?: string;
  snippet?: string;
}

/** Exact published snapshot for a quote reference that is still readable now. */
export interface ForumQuoteContentPreview {
  targetKind: "topic" | "reply";
  targetId: string;
  revisionId: string;
  locale: string;
  title: string | null;
  contentPlainText: string;
  content: string;
  contentHtml: string;
}

export interface CreateForumReplyWithQuotesInput {
  locale: string;
  content: RichTextDocument;
  parentReplyId?: string | null;
  quotes?: Array<{
    targetKind: "TOPIC" | "REPLY";
    targetId: string;
    revisionId: number;
  }>;
}

export interface CreateForumTopicWithQuotesInput {
  locale: string;
  categoryId: string;
  title: string;
  slug?: string | null;
  body: RichTextDocument;
  metadata?: Record<string, unknown>;
  tags: string[];
  channelSlugs?: string[];
  quotes?: Array<{
    targetKind: "TOPIC" | "REPLY";
    targetId: string;
    revisionId: number;
  }>;
}

const STOREFRONT_CATEGORIES_QUERY = `
  query StorefrontForumCategories($tenantId: UUID, $locale: String, $pagination: PaginationInput) {
    forumStorefrontCategories(tenantId: $tenantId, locale: $locale, pagination: $pagination) {
      pageInfo { totalCount }
      items {
        id effectiveLocale name slug description icon color imageUrl coverUrl parentId topicCount replyCount
      }
    }
  }
`;

const STOREFRONT_TOPICS_QUERY = `
  query StorefrontForumAudienceTopics($tenantId: UUID, $categoryId: UUID, $locale: String, $after: String, $perPage: Int, $search: String, $order: ForumTopicListOrder, $solvedOnly: Boolean!, $tagId: UUID) {
    forumStorefrontAudienceTopics(tenantId: $tenantId, categoryId: $categoryId, locale: $locale, after: $after, perPage: $perPage, search: $search, order: $order, solvedOnly: $solvedOnly, tagId: $tagId) {
      nextCursor
      items {
        id coverUrl effectiveLocale categoryId authorId title slug status isPinned isLocked replyCount createdAt solutionReplyId voteScore tagTerms { id name }
      }
    }
  }
`;

const STOREFRONT_UNREAD_TOPICS_QUERY = `
  query StorefrontForumUnreadTopics($tenantId: UUID, $categoryId: UUID, $locale: String, $after: String, $limit: Int, $search: String, $order: ForumTopicListOrder, $solvedOnly: Boolean!, $tagId: UUID) {
    forumStorefrontUnreadTopics(tenantId: $tenantId, categoryId: $categoryId, locale: $locale, after: $after, limit: $limit, unreadOnly: true, search: $search, order: $order, solvedOnly: $solvedOnly, tagId: $tagId) {
      nextCursor
      items {
        id coverUrl effectiveLocale categoryId authorId title slug status isPinned isLocked replyCount createdAt
        readStateExplicit lastReadPosition lastReadRevision unreadCount hasUnreadTopicRevision isUnread solutionReplyId tagTerms { id name }
      }
    }
  }
`;

const STOREFRONT_TOPIC_QUERY = `
  query StorefrontForumTopic($tenantId: UUID, $id: UUID!, $locale: String) {
    forumStorefrontAudienceTopic(tenantId: $tenantId, id: $id, locale: $locale) {
      id quoteRevisionId savedQuotes { targetKind targetId revisionId locale } effectiveLocale availableLocales categoryId authorId title slug
      body { document html }
      bodyPlainText status tagTerms { id name } isPinned isLocked replyCount solutionReplyId canManageSolution createdAt updatedAt canManageCover coverUrl
    }
  }
`;

const STOREFRONT_REPLIES_QUERY = `
  query StorefrontForumReplies($tenantId: UUID, $topicId: UUID!, $locale: String, $after: String, $perPage: Int) {
    forumStorefrontReplies(tenantId: $tenantId, topicId: $topicId, locale: $locale, after: $after, perPage: $perPage) {
      nextCursor
      items {
        id quoteRevisionId savedQuotes { targetKind targetId revisionId locale } effectiveLocale topicId authorId
        content { document html }
        contentPlainText status parentReplyId isSolution createdAt updatedAt
      }
    }
  }
`;

const STOREFRONT_QUOTE_CONTENT_QUERY = `
  query StorefrontForumQuoteContent($tenantId: UUID, $targetKind: GqlForumQuoteTargetKind!, $targetId: UUID!, $revisionId: String!, $locale: String!) {
    forumQuoteContent(tenantId: $tenantId, targetKind: $targetKind, targetId: $targetId, revisionId: $revisionId, locale: $locale) {
      targetKind targetId revisionId locale title contentPlainText content contentHtml
    }
  }
`;

const STOREFRONT_MEMBER_CARDS_QUERY = `
  query StorefrontForumMemberCards($userIds: [UUID!]!, $locale: String) {
    forumMemberCards(userIds: $userIds, locale: $locale) {
      userId avatarUrl
      profile {
        userId handle displayName tags avatarMediaId preferredLocale
      }
      forumStats {
        topicCount replyCount solutionCount
      }
    }
  }
`;

const MARK_TOPIC_READ_MUTATION = `
  mutation MarkStorefrontForumTopicRead($tenantId: UUID, $topicId: UUID!, $locale: String) {
    markForumStorefrontTopicRead(tenantId: $tenantId, topicId: $topicId, locale: $locale) {
      topicId
    }
  }
`;

const CREATE_REPLY_MUTATION = `
  mutation CreateForumReplyWithQuotes($tenantId: UUID, $topicId: UUID!, $input: CreateForumReplyWithQuotesInput!) {
    createForumReplyWithQuotes(tenantId: $tenantId, topicId: $topicId, input: $input) {
      id quoteRevisionId savedQuotes { targetKind targetId revisionId locale } effectiveLocale topicId authorId
      content { document html }
      contentPlainText status parentReplyId isSolution createdAt updatedAt
    }
  }
`;

const CREATE_TOPIC_MUTATION = `
  mutation CreateForumTopicWithQuotes($tenantId: UUID, $input: CreateForumTopicWithQuotesInput!) {
    createForumTopicWithQuotes(tenantId: $tenantId, input: $input) {
      id effectiveLocale categoryId authorId title slug status isPinned isLocked replyCount createdAt updatedAt tagTerms { id name }
    }
  }
`;

/**
 * `storefrontGraphql` resolves with `{ data, errors }` under Apollo's `errorPolicy: "all"`,
 * so a denied or failed field is indistinguishable from an empty list unless `errors` is
 * checked. Every forum read fails loudly here and each surface decides how to present the
 * failure; a null field without errors stays a legitimate "nothing here" result.
 */
function assertGraphqlResult(operation: string, result: GraphqlResponse<unknown>): void {
  const message = result.errors?.[0]?.message;
  if (message) {
    throw new Error(`${operation}: ${message}`);
  }
}

export async function fetchStorefrontCategories(options: {
  tenantId?: string;
  tenantSlug?: string;
  token?: string;
  locale?: string;
  limit?: number;
  offset?: number;
}): Promise<{ items: ForumCategoryListItem[]; total: number }> {
  const result = await storefrontGraphql<{
    forumStorefrontCategories: ForumCategoryConnection | null;
  }>({
    query: STOREFRONT_CATEGORIES_QUERY,
    tenant: options.tenantSlug,
    token: options.token,
    variables: {
      tenantId: options.tenantId,
      locale: options.locale,
      pagination: {
        offset: options.offset ?? 0,
        // No owner setting governs the category rail, so the widget keeps its own bound.
        limit: options.limit ?? 50,
      },
    },
  });

  assertGraphqlResult("forum categories", result);
  return readForumCategoryConnection(result.data?.forumStorefrontCategories);
}

/** Load the complete bounded, audience-visible category tree for navigation and posting. */
export async function fetchAllStorefrontCategories(options: {
  tenantId?: string;
  tenantSlug?: string;
  token?: string;
  locale?: string;
}): Promise<{ items: ForumCategoryListItem[]; total: number }> {
  return collectForumCategoryPages((offset, limit) =>
    fetchStorefrontCategories({ ...options, offset, limit })
  );
}

export async function fetchStorefrontTopics(options: {
  tenantId?: string;
  tenantSlug?: string;
  token?: string;
  categoryId?: string;
  search?: string;
  order?: 'LATEST' | 'TOP';
  solvedOnly?: boolean;
  tagId?: string;
  locale?: string;
  limit?: number;
  /** Opaque cursor returned as `nextCursor` by the previous page. */
  after?: string;
}): Promise<{ items: ForumTopicListItem[]; nextCursor: string | null }> {
  const result = await storefrontGraphql<{
    forumStorefrontAudienceTopics: { items: ForumTopicListItem[]; nextCursor: string | null };
  }>({
    query: STOREFRONT_TOPICS_QUERY,
    tenant: options.tenantSlug,
    token: options.token,
    variables: {
      tenantId: options.tenantId,
      categoryId: options.categoryId,
      search: options.search,
      order: options.order,
      solvedOnly: options.solvedOnly ?? false,
      ...(options.tagId && { tagId: options.tagId }),
      locale: options.locale,
      after: options.after,
      // Omitted page sizes resolve through the tenant's `topics_per_page` setting.
      perPage: options.limit,
    },
  });

  assertGraphqlResult("forum topic page", result);
  return (
    result.data?.forumStorefrontAudienceTopics ?? {
      items: [],
      nextCursor: null,
    }
  );
}

/** Read-state is an authenticated owner page, not a filter of the public feed. */
export async function fetchStorefrontUnreadTopics(options: {
  tenantId?: string;
  tenantSlug?: string;
  token: string;
  categoryId?: string;
  search?: string;
  order?: 'LATEST' | 'TOP';
  solvedOnly?: boolean;
  tagId?: string;
  locale?: string;
  limit?: number;
  after?: string;
}): Promise<{ items: ForumTopicListItem[]; nextCursor: string | null }> {
  const result = await storefrontGraphql<{
    forumStorefrontUnreadTopics: { items: ForumTopicListItem[]; nextCursor: string | null };
  }>({
    query: STOREFRONT_UNREAD_TOPICS_QUERY,
    tenant: options.tenantSlug,
    token: options.token,
    variables: {
      tenantId: options.tenantId,
      categoryId: options.categoryId,
      search: options.search,
      order: options.order,
      solvedOnly: options.solvedOnly ?? false,
      ...(options.tagId && { tagId: options.tagId }),
      locale: options.locale,
      after: options.after,
      limit: options.limit,
    },
  });

  assertGraphqlResult("forum unread topic page", result);
  return result.data?.forumStorefrontUnreadTopics ?? { items: [], nextCursor: null };
}

export async function fetchStorefrontTopic(options: {
  tenantId?: string;
  tenantSlug?: string;
  token?: string;
  topicId: string;
  locale?: string;
}, graphql: typeof storefrontGraphql = storefrontGraphql): Promise<ForumTopicDetail | null> {
  const result = await graphql<{
    forumStorefrontAudienceTopic: ForumTopicDetail | null;
  }>({
    query: STOREFRONT_TOPIC_QUERY,
    tenant: options.tenantSlug,
    token: options.token,
    variables: {
      tenantId: options.tenantId,
      id: options.topicId,
      locale: options.locale,
    },
  });

  assertGraphqlResult("forum topic", result);
  return result.data?.forumStorefrontAudienceTopic ?? null;
}

export async function fetchStorefrontReplies(options: {
  tenantId?: string;
  tenantSlug?: string;
  token?: string;
  topicId: string;
  locale?: string;
  /** Opaque cursor returned as `nextCursor` by the previous page. */
  after?: string | null;
  perPage?: number;
}, graphql: typeof storefrontGraphql = storefrontGraphql): Promise<{ items: ForumReplyDetail[]; nextCursor: string | null }> {
  const result = await graphql<{
    forumStorefrontReplies: { items: ForumReplyDetail[]; nextCursor: string | null };
  }>({
    query: STOREFRONT_REPLIES_QUERY,
    tenant: options.tenantSlug,
    token: options.token,
    variables: {
      tenantId: options.tenantId,
      topicId: options.topicId,
      locale: options.locale,
      after: options.after ?? null,
      // Omitted page sizes resolve through the tenant's `replies_per_page` setting.
      perPage: options.perPage,
    },
  });

  assertGraphqlResult("forum reply page", result);
  return (
    result.data?.forumStorefrontReplies ?? {
      items: [],
      nextCursor: null,
    }
  );
}

export async function fetchStorefrontQuoteContent(options: {
  tenantId?: string;
  tenantSlug?: string;
  token?: string;
  targetKind: "TOPIC" | "REPLY";
  targetId: string;
  revisionId: string;
  locale: string;
}): Promise<ForumQuoteContentPreview | null> {
  const result = await storefrontGraphql<{
    forumQuoteContent?: ForumQuoteContentPreview | null;
  }>({
    query: STOREFRONT_QUOTE_CONTENT_QUERY,
    tenant: options.tenantSlug,
    token: options.token,
    variables: {
      tenantId: options.tenantId,
      targetKind: options.targetKind,
      targetId: options.targetId,
      revisionId: options.revisionId,
      locale: options.locale,
    },
  });
  assertGraphqlResult("forum quote content", result);
  return result.data?.forumQuoteContent ?? null;
}

/** Open only a saved reference, never a current revision or route locale. */
export async function fetchSavedForumQuote(
  reference: ForumSavedQuoteReference,
  context: { tenantId?: string; tenantSlug?: string; token?: string },
): Promise<{ title: string | null; locale: string; view: RichTextView } | null> {
  if (
    (reference.targetKind !== "topic" && reference.targetKind !== "reply") ||
    !reference.locale || !/^[1-9]\d*$/.test(reference.revisionId)
  ) return null;
  const revisionId = reference.revisionId;
  if (revisionId.length > 19 || (revisionId.length === 19 && revisionId > '9223372036854775807')) return null;
  const snapshot = await fetchStorefrontQuoteContent({
    ...context,
    targetKind: reference.targetKind === "topic" ? "TOPIC" : "REPLY",
    targetId: reference.targetId,
    revisionId,
    locale: reference.locale,
  });
  if (!snapshot ||
    snapshot.targetKind !== reference.targetKind ||
    snapshot.targetId !== reference.targetId ||
    snapshot.revisionId !== revisionId ||
    snapshot.locale !== reference.locale ||
    (reference.targetKind === "topic") !== (snapshot.title !== null) ||
    typeof snapshot.contentHtml !== "string"
  ) return null;
  let document: unknown;
  try {
    document = JSON.parse(snapshot.content);
  } catch {
    return null;
  }
  if (!validateRichTextDocument(document, getRichTextProfile("discussion")).valid) return null;
  return { title: snapshot.title, locale: snapshot.locale,
    view: { document: document as RichTextDocument, html: snapshot.contentHtml } };
}

/** Authenticated member cards are supplementary. The owner accepts at most 100
 * distinct IDs per request; chunk deep-linked threads rather than failing the
 * whole profile batch after following several reply pages. */
export async function fetchForumMemberCards(options: {
  userIds: string[];
  locale?: string;
  tenantSlug?: string;
  token: string;
}): Promise<ForumMemberCard[]> {
  const ids = Array.from(new Set(options.userIds));
  const cards: ForumMemberCard[] = [];
  for (let offset = 0; offset < ids.length; offset += 100) {
    const result = await storefrontGraphql<{
      forumMemberCards: ForumMemberCard[];
    }>({
      query: STOREFRONT_MEMBER_CARDS_QUERY,
      tenant: options.tenantSlug,
      token: options.token,
      variables: { userIds: ids.slice(offset, offset + 100), locale: options.locale },
    });
    assertGraphqlResult("forum member cards", result);
    cards.push(...(result.data?.forumMemberCards ?? []));
  }
  return cards;
}

export async function changeForumTopicSolution(options: {
  tenantId?: string;
  tenantSlug?: string;
  token: string;
  topicId: string;
  replyId: string;
  clear: boolean;
}): Promise<boolean> {
  const result = await storefrontGraphql<{ applied: boolean }>({
    query: options.clear
      ? `mutation StorefrontRemoveForumAnswer($tenantId: UUID, $topicId: UUID!, $replyId: UUID!) {
          applied: clearForumTopicSolution(tenantId: $tenantId, topicId: $topicId, expectedReplyId: $replyId)
        }`
      : `mutation StorefrontAcceptForumAnswer($tenantId: UUID, $topicId: UUID!, $replyId: UUID!) {
          applied: markForumTopicSolution(tenantId: $tenantId, topicId: $topicId, replyId: $replyId)
        }`,
    tenant: options.tenantSlug,
    token: options.token,
    variables: {
      tenantId: options.tenantId,
      topicId: options.topicId,
      replyId: options.replyId,
    },
  });
  assertGraphqlResult("change forum topic solution", result);
  if (typeof result.data?.applied !== "boolean") {
    throw new Error("Missing forum solution result");
  }
  return result.data.applied;
}

export async function markForumTopicRead(options: {
  tenantId?: string;
  tenantSlug?: string;
  token: string;
  topicId: string;
  locale?: string;
}): Promise<void> {
  const result = await storefrontGraphql({
    query: MARK_TOPIC_READ_MUTATION,
    tenant: options.tenantSlug,
    token: options.token,
    variables: {
      tenantId: options.tenantId,
      topicId: options.topicId,
      locale: options.locale,
    },
  });
  assertGraphqlResult("mark forum topic read", result);
}

export async function createForumReply(options: {
  tenantId?: string;
  tenantSlug?: string;
  token: string;
  topicId: string;
  input: CreateForumReplyWithQuotesInput;
}): Promise<ForumReplyDetail | null> {
  const result = await storefrontGraphql<{
    createForumReplyWithQuotes: ForumReplyDetail;
  }>({
    query: CREATE_REPLY_MUTATION,
    tenant: options.tenantSlug,
    token: options.token,
    variables: {
      tenantId: options.tenantId,
      topicId: options.topicId,
      input: options.input,
    },
  });

  assertGraphqlResult("forum reply creation", result);
  return result.data?.createForumReplyWithQuotes ?? null;
}

export async function createForumTopic(options: {
  tenantId?: string;
  tenantSlug?: string;
  token: string;
  input: CreateForumTopicWithQuotesInput;
}): Promise<ForumTopicListItem | null> {
  const result = await storefrontGraphql<{
    createForumTopicWithQuotes: ForumTopicListItem;
  }>({
    query: CREATE_TOPIC_MUTATION,
    tenant: options.tenantSlug,
    token: options.token,
    variables: {
      tenantId: options.tenantId,
      input: options.input,
    },
  });

  assertGraphqlResult("forum topic creation", result);
  return result.data?.createForumTopicWithQuotes ?? null;
}

export interface StorefrontForumTopicRouteResolution {
  requestedLocale: string;
  requestedShortId: string;
  requestedSlug: string;
  disposition: 'CANONICAL' | 'REDIRECT' | 'GONE';
  canonical: {
    topicId: string;
    locale: string;
    shortId: string;
    slug: string;
    path: string;
  } | null;
}

const STOREFRONT_FORUM_TOPIC_ROUTE_QUERY = `
  query StorefrontForumTopicRouteDecision($tenantId: UUID, $locale: String!, $shortId: String!, $slug: String!) {
    forumStorefrontTopicRouteDecision(tenantId: $tenantId, locale: $locale, shortId: $shortId, slug: $slug) {
      requestedLocale
      requestedShortId
      requestedSlug
      disposition
      canonical {
        topicId
        locale
        shortId
        slug
        path
      }
    }
  }
`;

export async function resolveStorefrontTopicRoute(options: {
  tenantId?: string;
  tenantSlug?: string;
  token?: string;
  locale: string;
  shortId: string;
  slug: string;
}, graphql: typeof storefrontGraphql = storefrontGraphql): Promise<StorefrontForumTopicRouteResolution | null> {
  const result = await graphql<{
    forumStorefrontTopicRouteDecision: StorefrontForumTopicRouteResolution | null;
  }>({
    query: STOREFRONT_FORUM_TOPIC_ROUTE_QUERY,
    tenant: options.tenantSlug,
    token: options.token,
    variables: {
      tenantId: options.tenantId,
      locale: options.locale,
      shortId: options.shortId,
      slug: options.slug,
    },
  });

  assertGraphqlResult("forum topic route", result);
  return result.data?.forumStorefrontTopicRouteDecision ?? null;
}


export interface StorefrontForumCategoryRouteResolution {
  disposition: 'CANONICAL' | 'REDIRECT';
  canonical: {
    categoryId: string;
    locale: string;
    slug: string;
    path: string;
  };
}

const STOREFRONT_FORUM_CATEGORY_ROUTE_QUERY = `
  query StorefrontForumCategoryRoute($tenantId: UUID, $locale: String!, $slug: String!) {
    forumStorefrontCategoryRoute(tenantId: $tenantId, locale: $locale, slug: $slug) {
      disposition
      canonical { categoryId locale slug path }
    }
  }
`;

export async function resolveStorefrontCategoryRoute(options: {
  tenantId?: string;
  tenantSlug?: string;
  token?: string;
  locale: string;
  slug: string;
}, graphql: typeof storefrontGraphql = storefrontGraphql): Promise<StorefrontForumCategoryRouteResolution | null> {
  const result = await graphql<{
    forumStorefrontCategoryRoute: StorefrontForumCategoryRouteResolution | null;
  }>({
    query: STOREFRONT_FORUM_CATEGORY_ROUTE_QUERY,
    tenant: options.tenantSlug,
    token: options.token,
    variables: { tenantId: options.tenantId, locale: options.locale, slug: options.slug },
  });

  assertGraphqlResult("forum category route", result);
  return result.data?.forumStorefrontCategoryRoute ?? null;
}

export interface ForumTopicCover {
  mediaId: string | null;
  coverUrl?: string | null;
  sourceRevision: string;
  relationRevision: string;
}

export interface ForumTopicCoverEditorState {
  cover: ForumTopicCover;
  choices: { id: string; originalName: string }[];
  canChoose: boolean;
}

type ForumCoverRequest = {
  tenantSlug?: string;
  token: string;
  topicId: string;
  locale: string;
};

export async function fetchForumTopicCoverEditor(options: ForumCoverRequest): Promise<ForumTopicCoverEditorState> {
  const result = await storefrontGraphql<{ forumTopicCoverEditor: ForumTopicCoverEditorState }>({
    query: `query ForumTopicCoverEditor($topicId: UUID!, $locale: String!) {
      forumTopicCoverEditor(topicId: $topicId, locale: $locale) {
        cover { mediaId coverUrl sourceRevision relationRevision }
        choices { id originalName } canChoose
      }
    }`,
    tenant: options.tenantSlug,
    token: options.token,
    locale: options.locale,
    variables: { topicId: options.topicId, locale: options.locale },
  });
  assertGraphqlResult('load forum topic cover', result);
  if (!result.data?.forumTopicCoverEditor) throw new Error('Missing forum topic cover editor');
  return result.data.forumTopicCoverEditor;
}

export async function saveForumTopicCover(
  options: ForumCoverRequest,
  snapshot: ForumTopicCover,
  mediaId: string | null,
): Promise<ForumTopicCover> {
  const result = await storefrontGraphql<{ setForumTopicCover: ForumTopicCover }>({
    query: `mutation SetForumTopicCover($topicId: UUID!, $locale: String!, $input: SetForumTopicCoverInput!) {
      setForumTopicCover(topicId: $topicId, locale: $locale, input: $input) {
        mediaId coverUrl sourceRevision relationRevision
      }
    }`,
    tenant: options.tenantSlug,
    token: options.token,
    locale: options.locale,
    variables: {
      topicId: options.topicId, locale: options.locale,
      input: { mediaId, expectedSourceRevision: snapshot.sourceRevision, expectedRelationRevision: snapshot.relationRevision },
    },
  });
  assertGraphqlResult('save forum topic cover', result);
  if (!result.data?.setForumTopicCover) throw new Error('Missing forum topic cover result');
  return result.data.setForumTopicCover;
}
