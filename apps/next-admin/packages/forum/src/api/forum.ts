import { graphqlRequest } from '@/lib/graphql';
import type {
  ForumTopicMoveCommand,
  ForumTopicMoveReceipt
} from '../core/topic-move';
import type { RichTextDocument, RichTextView } from '@rustok/richtext';
import type {
  ForumTopicForkCommand,
  ForumTopicForkReceipt
} from '../core/topic-fork';
import type {
  ForumTopicMergeCandidate,
  ForumTopicMergeCommand,
  ForumTopicMergeReceipt
} from '../core/topic-merge';
import type {
  ForumTopicSlugRenameCommand,
  ForumTopicSlugRenameReceipt
} from '../core/topic-slug-rename';
import type {
  ForumTopicSplitCommand,
  ForumTopicSplitReceipt,
  ForumTopicSplitReplyPage
} from '../core/topic-split';

export interface GqlOpts {
  expectedSessionId?: string | null;
  tenantSlug?: string | null;
  tenantId?: string | null;
}

export interface ForumTopicSummary extends ForumTopicMergeCandidate {
  locale: string;
  effectiveLocale: string;
  slug: string;
}

export interface ForumCategoryOption {
  id: string;
  name: string;
  effectiveLocale: string;
}

interface ForumCategoriesResponse {
  forumCategories: {
    items: ForumCategoryOption[];
    pageInfo: {
      totalCount: number;
      hasNextPage: boolean;
      endCursor: string | null;
    };
  };
}

export interface ForumSavedQuoteReference {
  targetKind: string;
  targetId: string;
  revisionId: string;
  locale: string;
}

export interface ForumHistoricalQuote extends ForumSavedQuoteReference {
  title: string | null;
  contentPlainText: string;
}

export async function fetchForumHistoricalQuote(
  reference: ForumSavedQuoteReference,
  opts: GqlOpts
): Promise<ForumHistoricalQuote | null> {
  const targetKind =
    reference.targetKind === 'topic'
      ? 'TOPIC'
      : reference.targetKind === 'reply'
        ? 'REPLY'
        : null;
  const revisionId = reference.revisionId;
  if (
    !targetKind ||
    !reference.locale ||
    !/^[1-9][0-9]{0,18}$/.test(revisionId) ||
    (revisionId.length === 19 && revisionId > '9223372036854775807')
  )
    return null;
  const query = `
    query ForumAdminHistoricalQuote($tenantId: UUID, $targetKind: GqlForumQuoteTargetKind!, $targetId: UUID!, $revisionId: String!, $locale: String!) {
      forumQuoteContentOwner(tenantId: $tenantId, targetKind: $targetKind, targetId: $targetId, revisionId: $revisionId, locale: $locale) {
        targetKind targetId revisionId locale title contentPlainText
      }
    }
  `;
  const data = await graphqlRequest<
    {
      tenantId?: string | null;
      targetKind: string;
      targetId: string;
      revisionId: string;
      locale: string;
    },
    { forumQuoteContentOwner: ForumHistoricalQuote | null }
  >(
    query,
    {
      tenantId: opts.tenantId,
      targetKind,
      targetId: reference.targetId,
      revisionId,
      locale: reference.locale
    },
    undefined,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
  );
  return data.forumQuoteContentOwner;
}

export interface ForumTopicDetail {
  id: string;
  quoteRevisionId: string | null;
  savedQuotes: ForumSavedQuoteReference[];
  requestedLocale: string;
  locale: string;
  effectiveLocale: string;
  availableLocales: string[];
  categoryId: string;
  authorId?: string | null;
  title: string;
  slug: string;
  body: RichTextView;
  bodyPlainText: string;
  status: string;
  isDeleted: boolean;
  tags: string[];
  isPinned: boolean;
  isLocked: boolean;
  replyCount: number;
  createdAt: string;
  updatedAt: string;
}

export interface CreateForumTopicInput {
  locale: string;
  categoryId: string;
  title: string;
  slug?: string;
  body: RichTextDocument;
  metadata?: Record<string, unknown>;
  tags: string[];
  channelSlugs?: string[];
}

export interface UpdateForumTopicInput {
  locale: string;
  expectedSourceRevisionId: string;
  removeQuoteRevisionIds?: string[];
  title?: string;
  body?: RichTextDocument;
  metadata?: Record<string, unknown>;
  tags?: string[];
  channelSlugs?: string[];
}

export interface CreateForumReplyInput {
  locale: string;
  content: RichTextDocument;
  parentReplyId?: string;
}

const FORUM_TOPIC_FIELDS = `
  id
  quoteRevisionId
  savedQuotes { targetKind targetId revisionId locale }
  requestedLocale
  locale
  effectiveLocale
  availableLocales
  categoryId
  authorId
  title
  slug
  body { document html }
  bodyPlainText
  status
  isDeleted
  tags
  isPinned
  isLocked
  replyCount
  createdAt
  updatedAt
`;

const ADMIN_CATEGORY_PAGE_SIZE = 100;
/** Mirrors MAX_FORUM_CATEGORY_TREE_NODES in the Rust Forum owner contract. */
const MAX_ADMIN_FORUM_CATEGORIES = 2048;

export async function listForumCategories(
  opts: GqlOpts = {},
  input: { locale?: string; first?: number } = {}
): Promise<ForumCategoryOption[]> {
  const requestedPageSize = input.first ?? ADMIN_CATEGORY_PAGE_SIZE;
  if (!Number.isSafeInteger(requestedPageSize) || requestedPageSize <= 0) {
    throw new Error('Forum category page size must be a positive integer');
  }
  const pageSize = Math.min(requestedPageSize, ADMIN_CATEGORY_PAGE_SIZE);
  const query = `
    query ForumCategories($tenantId: UUID, $locale: String, $pagination: PaginationInput!) {
      forumCategories(tenantId: $tenantId, locale: $locale, pagination: $pagination) {
        items {
          id
          name
          effectiveLocale
        }
        pageInfo {
          totalCount
          hasNextPage
          endCursor
        }
      }
    }
  `;

  const items: ForumCategoryOption[] = [];
  const seenIds = new Set<string>();
  const seenCursors = new Set<string>();
  let totalCount: number | null = null;
  let after: string | null = null;

  for (;;) {
    const data: ForumCategoriesResponse = await graphqlRequest<
      {
        tenantId?: string | null;
        locale?: string;
        pagination: { first: number; after: string | null };
      },
      ForumCategoriesResponse
    >(
      query,
      {
        tenantId: opts.tenantId,
        locale: input.locale,
        pagination: { first: pageSize, after }
      },
      undefined,
      opts.tenantSlug,
      { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
    );

    const page = data.forumCategories;
    if (!page || !Array.isArray(page.items) || !page.pageInfo) {
      throw new Error('Forum category pagination returned an invalid page');
    }

    const pageTotal = page.pageInfo.totalCount;
    if (!Number.isSafeInteger(pageTotal) || pageTotal < 0) {
      throw new Error('Forum category pagination returned an invalid total');
    }
    if (pageTotal > MAX_ADMIN_FORUM_CATEGORIES) {
      throw new Error('Forum category count exceeds the owner limit');
    }
    if (totalCount !== null && pageTotal !== totalCount) {
      throw new Error('Forum category total changed during pagination');
    }
    totalCount = pageTotal;

    const expectedLength = Math.min(
      pageSize,
      Math.max(0, pageTotal - items.length)
    );
    if (page.items.length !== expectedLength) {
      throw new Error('Forum category page is incomplete');
    }

    for (const item of page.items) {
      if (!item || typeof item.id !== 'string' || item.id.length === 0) {
        throw new Error('Forum category page contains an invalid category');
      }
      if (seenIds.has(item.id)) {
        throw new Error('Forum category page contains a duplicate category');
      }
      seenIds.add(item.id);
      items.push(item);
    }

    if (typeof page.pageInfo.hasNextPage !== 'boolean') {
      throw new Error('Forum category pagination returned invalid page info');
    }
    if (!page.pageInfo.hasNextPage) {
      if (items.length !== pageTotal) {
        throw new Error('Forum category page is incomplete');
      }
      return items;
    }

    const nextCursor = page.pageInfo.endCursor;
    if (
      typeof nextCursor !== 'string' ||
      nextCursor.length === 0 ||
      page.items.length === 0 ||
      seenCursors.has(nextCursor)
    ) {
      throw new Error('Forum category pagination did not advance');
    }
    seenCursors.add(nextCursor);
    after = nextCursor;
  }
}

export async function getForumTopic(
  id: string,
  opts: GqlOpts = {},
  locale?: string
): Promise<ForumTopicDetail | null> {
  const query = `
    query ForumTopic($tenantId: UUID, $id: UUID!, $locale: String) {
      forumTopic(tenantId: $tenantId, id: $id, locale: $locale) {
        ${FORUM_TOPIC_FIELDS}
      }
    }
  `;

  const data = await graphqlRequest<
    { tenantId?: string | null; id: string; locale?: string },
    { forumTopic: ForumTopicDetail | null }
  >(
    query,
    { tenantId: opts.tenantId, id, locale },
    undefined,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
  );

  return data.forumTopic;
}

export async function createForumTopic(
  input: CreateForumTopicInput,
  opts: GqlOpts = {}
): Promise<ForumTopicDetail> {
  const mutation = `
    mutation CreateForumTopic($tenantId: UUID, $input: CreateForumTopicInput!) {
      createForumTopic(tenantId: $tenantId, input: $input) {
        ${FORUM_TOPIC_FIELDS}
      }
    }
  `;

  const data = await graphqlRequest<
    { tenantId?: string | null; input: CreateForumTopicInput },
    { createForumTopic: ForumTopicDetail }
  >(mutation, { tenantId: opts.tenantId, input }, undefined, opts.tenantSlug, {
    tenantId: opts.tenantId,
    expectedSessionId: opts.expectedSessionId
  });

  return data.createForumTopic;
}

export async function updateForumTopic(
  id: string,
  input: UpdateForumTopicInput,
  opts: GqlOpts = {}
): Promise<ForumTopicDetail> {
  const mutation = `
    mutation UpdateForumTopic($tenantId: UUID, $id: UUID!, $input: UpdateForumTopicInput!) {
      updateForumTopic(tenantId: $tenantId, id: $id, input: $input) {
        ${FORUM_TOPIC_FIELDS}
      }
    }
  `;

  const data = await graphqlRequest<
    {
      tenantId?: string | null;
      id: string;
      input: UpdateForumTopicInput;
    },
    { updateForumTopic: ForumTopicDetail }
  >(
    mutation,
    { tenantId: opts.tenantId, id, input },
    undefined,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
  );

  return data.updateForumTopic;
}

/** Load every owner-visible candidate for admin topic selectors. Never return a partial list. */
const ADMIN_TOPIC_PAGE_SIZE = 100;
const ADMIN_TOPIC_LOAD_LIMIT = 5_000;

export async function listForumTopics(
  opts: GqlOpts = {},
  input: { locale?: string } = {}
): Promise<ForumTopicSummary[]> {
  const items: ForumTopicSummary[] = [];
  const seenTopicIds = new Set<string>();
  const seenCursors = new Set<string>();
  let after: string | null = null;

  for (;;) {
    const data: {
      forumTopics?: {
        items?: ForumTopicSummary[];
        nextCursor?: string | null;
      } | null;
    } = await graphqlRequest<
      {
        tenantId: string;
        locale?: string;
        after: string | null;
        perPage: number;
      },
      {
        forumTopics?: {
          items?: ForumTopicSummary[];
          nextCursor?: string | null;
        } | null;
      }
    >(
      `
        query AdminForumTopics($tenantId: UUID!, $locale: String, $after: String, $perPage: Int) {
          forumTopics(tenantId: $tenantId, locale: $locale, after: $after, perPage: $perPage) {
            items {
              id
              title
              slug
              locale
              effectiveLocale
              categoryId
              replyCount
              solutionReplyId
            }
            nextCursor
          }
        }
      `,
      {
        tenantId: opts.tenantId!,
        locale: input.locale,
        after,
        perPage: ADMIN_TOPIC_PAGE_SIZE
      },
      undefined,
      opts.tenantSlug,
      { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
    );

    const page = data?.forumTopics;
    if (!page || !Array.isArray(page.items)) {
      throw new Error('Forum topic pagination returned an invalid page.');
    }
    if (page.items.length > ADMIN_TOPIC_PAGE_SIZE) {
      throw new Error('Forum topic page exceeded the owner page size.');
    }

    for (const topic of page.items) {
      if (!topic || typeof topic.id !== 'string' || !topic.id.trim()) {
        throw new Error('Forum topic page contains an invalid topic identity.');
      }
      if (seenTopicIds.has(topic.id)) {
        throw new Error('Forum topic pagination contains a duplicate topic.');
      }
      seenTopicIds.add(topic.id);
      items.push(topic);
    }

    if (items.length > ADMIN_TOPIC_LOAD_LIMIT) {
      throw new Error(
        'Forum topic count exceeds the owner limit of ' +
          ADMIN_TOPIC_LOAD_LIMIT +
          '.'
      );
    }

    const nextCursor = page.nextCursor;
    if (nextCursor === null) return items;
    if (
      typeof nextCursor !== 'string' ||
      !nextCursor.trim() ||
      page.items.length === 0 ||
      seenCursors.has(nextCursor)
    ) {
      throw new Error('Forum topic pagination did not advance.');
    }
    seenCursors.add(nextCursor);
    after = nextCursor;
  }
}
/** Upper bound for admin operations that need a whole thread. Above it the load is refused. */
const ADMIN_REPLY_LOAD_LIMIT = 5_000;
const ADMIN_REPLY_PAGE_SIZE = 100;

export async function listForumTopicReplies(
  topicId: string,
  opts: GqlOpts = {},
  input: { locale?: string } = {}
): Promise<ForumTopicSplitReplyPage> {
  const query = `
    query ForumTopicSplitReplies(
      $tenantId: UUID!
      $topicId: UUID!
      $locale: String
      $after: String
      $perPage: Int
    ) {
      forumReplies(
        tenantId: $tenantId
        topicId: $topicId
        locale: $locale
        after: $after
        perPage: $perPage
      ) {
        nextCursor
        items {
          id
          contentPreview: contentPlainText
          status
          parentReplyId
          createdAt
        }
      }
    }
  `;

  // Split and fork need every reply, so walk the keyset cursor to the end.
  // A repeated cursor, empty intermediate page or duplicate identity means the
  // result is not a stable complete thread and must never reach a destructive command.
  const items: ForumTopicSplitReplyPage['items'] = [];
  const seenReplyIds = new Set<string>();
  const seenCursors = new Set<string>();
  let after: string | null = null;

  type ForumRepliesQueryResult = {
    forumReplies: {
      nextCursor: string | null;
      items: ForumTopicSplitReplyPage['items'];
    };
  };

  for (;;) {
    const data: ForumRepliesQueryResult = await graphqlRequest<
      {
        tenantId: string;
        topicId: string;
        locale?: string;
        after: string | null;
        perPage: number;
      },
      ForumRepliesQueryResult
    >(
      query,
      {
        tenantId: opts.tenantId!,
        topicId,
        locale: input.locale,
        after,
        perPage: ADMIN_REPLY_PAGE_SIZE
      },
      undefined,
      opts.tenantSlug,
      { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
    );

    const page = data.forumReplies;
    if (!page || !Array.isArray(page.items)) {
      throw new Error('Forum reply pagination returned an invalid page');
    }
    if (page.items.length > ADMIN_REPLY_PAGE_SIZE) {
      throw new Error('Forum reply page exceeded the owner limit');
    }

    for (const reply of page.items) {
      if (!reply || typeof reply.id !== 'string' || reply.id.length === 0) {
        throw new Error('Forum reply page contains an invalid reply');
      }
      if (seenReplyIds.has(reply.id)) {
        throw new Error('Forum reply pagination contains a duplicate reply');
      }
      seenReplyIds.add(reply.id);
      items.push(reply);
    }
    if (items.length > ADMIN_REPLY_LOAD_LIMIT) {
      throw new Error(
        `Topic has more than ${ADMIN_REPLY_LOAD_LIMIT} replies and cannot be loaded for this operation`
      );
    }

    const nextCursor = page.nextCursor;
    if (nextCursor === null) {
      return { items };
    }
    if (
      typeof nextCursor !== 'string' ||
      nextCursor.length === 0 ||
      page.items.length === 0 ||
      seenCursors.has(nextCursor)
    ) {
      throw new Error('Forum reply pagination did not advance');
    }
    seenCursors.add(nextCursor);
    after = nextCursor;
  }
}

export async function createForumReply(
  topicId: string,
  input: CreateForumReplyInput,
  opts: GqlOpts = {}
): Promise<string> {
  const mutation = `
    mutation CreateForumReply($tenantId: UUID, $topicId: UUID!, $input: CreateForumReplyInput!) {
      createForumReply(tenantId: $tenantId, topicId: $topicId, input: $input) {
        id
      }
    }
  `;

  const data = await graphqlRequest<
    {
      tenantId?: string | null;
      topicId: string;
      input: CreateForumReplyInput;
    },
    { createForumReply: { id: string } }
  >(
    mutation,
    { tenantId: opts.tenantId, topicId, input },
    undefined,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
  );

  return data.createForumReply.id;
}

export async function mergeForumTopics(
  command: ForumTopicMergeCommand,
  opts: GqlOpts = {}
): Promise<ForumTopicMergeReceipt> {
  if (command.selectedSolutionReplyId) {
    const mutation = `
      mutation MergeForumTopicResolvingSolution(
        $tenantId: UUID
        $targetTopicId: UUID!
        $input: ResolveForumTopicMergeSolutionGraphqlInput!
      ) {
        mergeForumTopicResolvingSolution(
          tenantId: $tenantId
          targetTopicId: $targetTopicId
          input: $input
        ) {
          merge {
            operationId
            eventId
            sourceTopicId
            targetTopicId
            categoryId
            actorId
            reason
            movedReplyCount
            movedPublishedReplyCount
            resultingPublishedReplyCount
            positionOffset
            mergedAt
          }
        }
      }
    `;
    const data = await graphqlRequest<
      {
        tenantId?: string | null;
        targetTopicId: string;
        input: {
          operationId: string;
          sourceTopicId: string;
          selectedSolutionReplyId: string;
          reason: string;
        };
      },
      {
        mergeForumTopicResolvingSolution: { merge: ForumTopicMergeReceipt };
      }
    >(
      mutation,
      {
        tenantId: opts.tenantId,
        targetTopicId: command.targetTopicId,
        input: {
          operationId: command.operationId,
          sourceTopicId: command.sourceTopicId,
          selectedSolutionReplyId: command.selectedSolutionReplyId,
          reason: command.reason
        }
      },
      undefined,
      opts.tenantSlug,
      { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
    );
    return data.mergeForumTopicResolvingSolution.merge;
  }

  const mutation = `
    mutation MergeForumTopic(
      $tenantId: UUID
      $targetTopicId: UUID!
      $input: MergeForumTopicGraphqlInput!
    ) {
      mergeForumTopic(
        tenantId: $tenantId
        targetTopicId: $targetTopicId
        input: $input
      ) {
        operationId
        eventId
        sourceTopicId
        targetTopicId
        categoryId
        actorId
        reason
        movedReplyCount
        movedPublishedReplyCount
        resultingPublishedReplyCount
        positionOffset
        mergedAt
      }
    }
  `;
  const data = await graphqlRequest<
    {
      tenantId?: string | null;
      targetTopicId: string;
      input: {
        operationId: string;
        sourceTopicId: string;
        reason: string;
      };
    },
    { mergeForumTopic: ForumTopicMergeReceipt }
  >(
    mutation,
    {
      tenantId: opts.tenantId,
      targetTopicId: command.targetTopicId,
      input: {
        operationId: command.operationId,
        sourceTopicId: command.sourceTopicId,
        reason: command.reason
      }
    },
    undefined,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
  );
  return data.mergeForumTopic;
}

export async function moveForumTopic(
  command: ForumTopicMoveCommand,
  opts: GqlOpts = {}
): Promise<ForumTopicMoveReceipt> {
  const mutation = `
    mutation MoveForumTopic(
      $tenantId: UUID
      $topicId: UUID!
      $input: MoveForumTopicGraphqlInput!
    ) {
      moveForumTopic(
        tenantId: $tenantId
        topicId: $topicId
        input: $input
      ) {
        operationId
        eventId
        topicId
        sourceCategoryId
        targetCategoryId
        actorId
        reason
        publishedReplyCount
        movedAt
      }
    }
  `;

  const data = await graphqlRequest<
    {
      tenantId?: string | null;
      topicId: string;
      input: {
        operationId: string;
        targetCategoryId: string;
        reason: string;
      };
    },
    { moveForumTopic: ForumTopicMoveReceipt }
  >(
    mutation,
    {
      tenantId: opts.tenantId,
      topicId: command.topicId,
      input: {
        operationId: command.operationId,
        targetCategoryId: command.targetCategoryId,
        reason: command.reason
      }
    },
    undefined,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
  );

  return data.moveForumTopic;
}

export async function renameForumTopicSlug(
  command: ForumTopicSlugRenameCommand,
  opts: GqlOpts = {}
): Promise<ForumTopicSlugRenameReceipt> {
  const mutation = `
    mutation RenameForumTopicSlug(
      $tenantId: UUID
      $topicId: UUID!
      $input: RenameForumTopicSlugGraphqlInput!
    ) {
      renameForumTopicSlug(
        tenantId: $tenantId
        topicId: $topicId
        input: $input
      ) {
        topicId
        locale
        previousSlug
        slug
        previousPath
        canonical {
          topicId
          locale
          shortId
          slug
          path
        }
        aliasId
        changed
      }
    }
  `;

  const data = await graphqlRequest<
    {
      tenantId?: string | null;
      topicId: string;
      input: { locale: string; slug: string };
    },
    { renameForumTopicSlug: ForumTopicSlugRenameReceipt }
  >(
    mutation,
    {
      tenantId: opts.tenantId,
      topicId: command.topicId,
      input: {
        locale: command.locale,
        slug: command.slug
      }
    },
    undefined,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
  );

  return data.renameForumTopicSlug;
}

export async function splitForumTopicReplies(
  command: ForumTopicSplitCommand,
  opts: GqlOpts = {}
): Promise<ForumTopicSplitReceipt> {
  const mutation = `
    mutation SplitForumTopicReplies(
      $tenantId: UUID
      $sourceTopicId: UUID!
      $input: SplitForumTopicRepliesGraphqlInput!
    ) {
      splitForumTopicReplies(
        tenantId: $tenantId
        sourceTopicId: $sourceTopicId
        input: $input
      ) {
        operationId
        eventId
        sourceTopicId
        targetTopicId
        categoryId
        actorId
        reason
        movedReplyCount
        movedPublishedReplyCount
        sourceResultingPublishedReplyCount
        targetResultingPublishedReplyCount
        solutionReplyId
        splitAt
      }
    }
  `;

  const data = await graphqlRequest<
    {
      tenantId?: string | null;
      sourceTopicId: string;
      input: {
        operationId: string;
        targetTopicId: string;
        replyIds: string[];
        locale: string;
        title: string;
        slug?: string;
        reason: string;
      };
    },
    { splitForumTopicReplies: ForumTopicSplitReceipt }
  >(
    mutation,
    {
      tenantId: opts.tenantId,
      sourceTopicId: command.sourceTopicId,
      input: {
        operationId: command.operationId,
        targetTopicId: command.targetTopicId,
        replyIds: command.replyIds,
        locale: command.locale,
        title: command.title,
        slug: command.slug,
        reason: command.reason
      }
    },
    undefined,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
  );

  return data.splitForumTopicReplies;
}

export async function forkForumTopicReplyBranch(
  command: ForumTopicForkCommand,
  opts: GqlOpts = {}
): Promise<ForumTopicForkReceipt> {
  const mutation = `
    mutation ForkForumTopicReplyBranch(
      $tenantId: UUID
      $sourceTopicId: UUID!
      $input: ForkForumTopicReplyBranchGraphqlInput!
    ) {
      forkForumTopicReplyBranch(
        tenantId: $tenantId
        sourceTopicId: $sourceTopicId
        input: $input
      ) {
        operationId
        eventId
        sourceTopicId
        targetTopicId
        rootReplyId
        categoryId
        actorId
        reason
        copiedReplyCount
        copiedPublishedReplyCount
        copiedBodyCount
        copiedReplyRevisionCount
        copiedRelationRevisionCount
        copiedMentionCount
        copiedQuoteCount
        forkedAt
      }
    }
  `;

  const data = await graphqlRequest<
    {
      tenantId?: string | null;
      sourceTopicId: string;
      input: {
        operationId: string;
        targetTopicId: string;
        rootReplyId: string;
        locale: string;
        title: string;
        slug?: string;
        reason: string;
      };
    },
    { forkForumTopicReplyBranch: ForumTopicForkReceipt }
  >(
    mutation,
    {
      tenantId: opts.tenantId,
      sourceTopicId: command.sourceTopicId,
      input: {
        operationId: command.operationId,
        targetTopicId: command.targetTopicId,
        rootReplyId: command.rootReplyId,
        locale: command.locale,
        title: command.title,
        slug: command.slug,
        reason: command.reason
      }
    },
    undefined,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
  );

  return data.forkForumTopicReplyBranch;
}

export interface AdminCategoryTreeNode {
  id: string;
  parentId: string | null;
  depth: number;
  position: number;
  requestedLocale: string;
  effectiveLocale: string;
  name: string;
  slug: string;
  description: string | null;
  icon: string | null;
  color: string | null;
  moderated: boolean;
  allowsTopics: boolean;
  archivedAt: string | null;
  isArchived: boolean;
  topicCount: number;
  replyCount: number;
  children: AdminCategoryTreeNode[];
}

export interface CreateAdminCategoryInput {
  locale: string;
  name: string;
  slug: string;
  description?: string | null;
  icon?: string | null;
  color?: string | null;
  parentId?: string | null;
  position?: number | null;
  moderated: boolean;
  allowsTopics?: boolean;
}

export interface UpdateAdminCategoryInput {
  locale: string;
  name?: string | null;
  slug?: string | null;
  description?: string | null;
  icon?: string | null;
  color?: string | null;
  position?: number | null;
  moderated?: boolean | null;
  allowsTopics?: boolean | null;
}

/** Mirrors the owner's maximum zero-based category depth. */
const ADMIN_CATEGORY_TREE_MAX_DEPTH = 16;

function buildCategoryTreeFields(remainingDepth: number): string {
  const fields =
    'id parentId depth position requestedLocale effectiveLocale name slug description icon color moderated allowsTopics archivedAt isArchived topicCount replyCount';
  if (remainingDepth <= 0) return fields;
  return `${fields} children { ${buildCategoryTreeFields(remainingDepth - 1)} }`;
}

export async function fetchAdminCategoryTree(
  opts: GqlOpts = {},
  locale?: string
): Promise<AdminCategoryTreeNode[]> {
  const query = `
    query ForumCategoryTree($locale: String) {
      forumCategoryTree(locale: $locale) {
        totalNodes
        maxDepth
        roots {
          ${buildCategoryTreeFields(ADMIN_CATEGORY_TREE_MAX_DEPTH)}
        }
      }
    }
  `;

  const data = await graphqlRequest<
    { locale?: string },
    {
      forumCategoryTree: {
        roots: AdminCategoryTreeNode[];
        totalNodes: number;
        maxDepth: number;
      };
    }
  >(query, { locale }, undefined, opts.tenantSlug, {
    tenantId: opts.tenantId,
    expectedSessionId: opts.expectedSessionId
  });

  const tree = data.forumCategoryTree;
  if (
    !tree ||
    !Array.isArray(tree.roots) ||
    !Number.isSafeInteger(tree.totalNodes) ||
    tree.totalNodes < 0 ||
    tree.totalNodes > MAX_ADMIN_FORUM_CATEGORIES ||
    !Number.isSafeInteger(tree.maxDepth) ||
    tree.maxDepth < 0 ||
    tree.maxDepth > ADMIN_CATEGORY_TREE_MAX_DEPTH
  ) {
    throw new Error('Forum category tree returned invalid metadata');
  }

  const categories = flattenCategoryTree(tree.roots);
  if (categories.length !== tree.totalNodes) {
    throw new Error('Forum category tree is incomplete');
  }
  const observedMaxDepth = categories.reduce(
    (maxDepth, category) => Math.max(maxDepth, category.depth),
    0
  );
  if (observedMaxDepth !== tree.maxDepth) {
    throw new Error('Forum category tree depth is incomplete');
  }

  return tree.roots;
}

export function flattenCategoryTree(
  nodes: AdminCategoryTreeNode[]
): AdminCategoryTreeNode[] {
  const result: AdminCategoryTreeNode[] = [];
  function traverse(list: AdminCategoryTreeNode[]) {
    for (const item of list) {
      result.push(item);
      if (item.children && item.children.length > 0) {
        traverse(item.children);
      }
    }
  }
  traverse(nodes);
  return result;
}

export async function createAdminCategory(
  input: CreateAdminCategoryInput,
  opts: GqlOpts = {}
): Promise<ForumCategoryOption> {
  const mutation = `
    mutation CreateForumCategory($input: CreateForumCategoryInput!) {
      createForumCategory(input: $input) {
        id
        name
        effectiveLocale
      }
    }
  `;

  const data = await graphqlRequest<
    { input: CreateAdminCategoryInput },
    { createForumCategory: ForumCategoryOption }
  >(
    mutation,
    {
      input: {
        locale: input.locale,
        name: input.name,
        slug: input.slug,
        description: input.description,
        icon: input.icon,
        color: input.color,
        parentId: input.parentId,
        position: input.position,
        moderated: input.moderated,
        allowsTopics: input.allowsTopics
      }
    },
    undefined,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
  );

  return data.createForumCategory;
}

export async function updateAdminCategory(
  id: string,
  input: UpdateAdminCategoryInput,
  opts: GqlOpts = {}
): Promise<ForumCategoryOption> {
  const mutation = `
    mutation UpdateForumCategory($id: UUID!, $input: UpdateForumCategoryInput!) {
      updateForumCategory(id: $id, input: $input) {
        id
        name
        effectiveLocale
      }
    }
  `;

  const data = await graphqlRequest<
    { id: string; input: UpdateAdminCategoryInput },
    { updateForumCategory: ForumCategoryOption }
  >(
    mutation,
    {
      id,
      input: {
        locale: input.locale,
        name: input.name,
        slug: input.slug,
        description: input.description,
        icon: input.icon,
        color: input.color,
        position: input.position,
        moderated: input.moderated,
        allowsTopics: input.allowsTopics
      }
    },
    undefined,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
  );

  return data.updateForumCategory;
}

export async function moveAdminCategory(
  categoryId: string,
  input: { parentId?: string | null; position: number },
  opts: GqlOpts = {}
): Promise<void> {
  const mutation = `
    mutation MoveForumCategory($categoryId: UUID!, $input: MoveForumCategoryInput!) {
      moveForumCategory(categoryId: $categoryId, input: $input) {
        moved { id }
      }
    }
  `;

  await graphqlRequest<
    {
      categoryId: string;
      input: { parent_id: string | null; position: number };
    },
    { moveForumCategory: { moved: { id: string } } }
  >(
    mutation,
    {
      categoryId,
      input: {
        parent_id: input.parentId ?? null,
        position: input.position
      }
    },
    undefined,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
  );
}

export async function setAdminCategoryTopicPolicy(
  categoryId: string,
  allowsTopics: boolean,
  opts: GqlOpts = {}
): Promise<void> {
  const mutation = `
    mutation SetForumCategoryTopicPolicy($categoryId: UUID!, $input: UpdateForumCategoryTopicPolicyInput!) {
      setForumCategoryTopicPolicy(categoryId: $categoryId, input: $input) {
        category_id
        allows_topics
      }
    }
  `;

  await graphqlRequest<
    { categoryId: string; input: { allows_topics: boolean } },
    {
      setForumCategoryTopicPolicy: {
        category_id: string;
        allows_topics: boolean;
      };
    }
  >(
    mutation,
    {
      categoryId,
      input: { allows_topics: allowsTopics }
    },
    undefined,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
  );
}

export async function archiveAdminCategorySubtree(
  categoryId: string,
  opts: GqlOpts = {}
): Promise<void> {
  const mutation = `
    mutation ArchiveForumCategorySubtree($categoryId: UUID!) {
      archiveForumCategorySubtree(categoryId: $categoryId) {
        root_id
        archived
      }
    }
  `;

  await graphqlRequest<{ categoryId: string }, unknown>(
    mutation,
    { categoryId },
    undefined,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
  );
}

export async function restoreAdminCategorySubtree(
  categoryId: string,
  opts: GqlOpts = {}
): Promise<void> {
  const mutation = `
    mutation RestoreForumCategorySubtree($categoryId: UUID!) {
      restoreForumCategorySubtree(categoryId: $categoryId) {
        root_id
        archived
      }
    }
  `;

  await graphqlRequest<{ categoryId: string }, unknown>(
    mutation,
    { categoryId },
    undefined,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
  );
}

export async function deleteAdminCategory(
  id: string,
  opts: GqlOpts = {}
): Promise<void> {
  const mutation = `
    mutation DeleteForumCategory($id: UUID!) {
      deleteForumCategory(id: $id)
    }
  `;

  await graphqlRequest<{ id: string }, { deleteForumCategory: boolean }>(
    mutation,
    { id },
    undefined,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
  );
}

export async function pinForumTopic(
  id: string,
  pinned: boolean,
  opts: GqlOpts = {}
): Promise<boolean> {
  const mutation = `
    mutation PinForumTopic($tenantId: UUID, $id: UUID!, $pinned: Boolean!) {
      pinForumTopic(tenantId: $tenantId, id: $id, pinned: $pinned)
    }
  `;

  const data = await graphqlRequest<
    { tenantId?: string | null; id: string; pinned: boolean },
    { pinForumTopic: boolean }
  >(
    mutation,
    { tenantId: opts.tenantId, id, pinned },
    undefined,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
  );

  return data.pinForumTopic;
}

export async function lockForumTopic(
  id: string,
  locked: boolean,
  opts: GqlOpts = {}
): Promise<boolean> {
  const mutation = `
    mutation LockForumTopic($tenantId: UUID, $id: UUID!, $locked: Boolean!) {
      lockForumTopic(tenantId: $tenantId, id: $id, locked: $locked)
    }
  `;

  const data = await graphqlRequest<
    { tenantId?: string | null; id: string; locked: boolean },
    { lockForumTopic: boolean }
  >(
    mutation,
    { tenantId: opts.tenantId, id, locked },
    undefined,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
  );

  return data.lockForumTopic;
}

export async function closeForumTopic(
  id: string,
  opts: GqlOpts = {}
): Promise<boolean> {
  const mutation = `
    mutation CloseForumTopic($tenantId: UUID, $id: UUID!) {
      closeForumTopic(tenantId: $tenantId, id: $id)
    }
  `;

  const data = await graphqlRequest<
    { tenantId?: string | null; id: string },
    { closeForumTopic: boolean }
  >(mutation, { tenantId: opts.tenantId, id }, undefined, opts.tenantSlug, {
    tenantId: opts.tenantId,
    expectedSessionId: opts.expectedSessionId
  });

  return data.closeForumTopic;
}

export async function reopenForumTopic(
  id: string,
  opts: GqlOpts = {}
): Promise<boolean> {
  const mutation = `
    mutation ReopenForumTopic($tenantId: UUID, $id: UUID!) {
      reopenForumTopic(tenantId: $tenantId, id: $id)
    }
  `;

  const data = await graphqlRequest<
    { tenantId?: string | null; id: string },
    { reopenForumTopic: boolean }
  >(mutation, { tenantId: opts.tenantId, id }, undefined, opts.tenantSlug, {
    tenantId: opts.tenantId,
    expectedSessionId: opts.expectedSessionId
  });

  return data.reopenForumTopic;
}

export async function deleteForumTopic(
  id: string,
  opts: GqlOpts = {}
): Promise<boolean> {
  const mutation = `
    mutation DeleteForumTopic($tenantId: UUID, $id: UUID!) {
      deleteForumTopic(tenantId: $tenantId, id: $id)
    }
  `;

  const data = await graphqlRequest<
    { tenantId?: string | null; id: string },
    { deleteForumTopic: boolean }
  >(mutation, { tenantId: opts.tenantId, id }, undefined, opts.tenantSlug, {
    tenantId: opts.tenantId,
    expectedSessionId: opts.expectedSessionId
  });

  return data.deleteForumTopic;
}

export async function restoreForumTopic(
  id: string,
  opts: GqlOpts = {}
): Promise<boolean> {
  const mutation = `
    mutation RestoreForumTopic($tenantId: UUID, $id: UUID!) {
      restoreForumTopic(tenantId: $tenantId, id: $id)
    }
  `;

  const data = await graphqlRequest<
    { tenantId?: string | null; id: string },
    { restoreForumTopic: boolean }
  >(mutation, { tenantId: opts.tenantId, id }, undefined, opts.tenantSlug, {
    tenantId: opts.tenantId,
    expectedSessionId: opts.expectedSessionId
  });

  return data.restoreForumTopic;
}

export async function deleteForumReply(
  id: string,
  opts: GqlOpts = {}
): Promise<boolean> {
  const mutation = `
    mutation DeleteForumReply($tenantId: UUID, $id: UUID!) {
      deleteForumReply(tenantId: $tenantId, id: $id)
    }
  `;

  const data = await graphqlRequest<
    { tenantId?: string | null; id: string },
    { deleteForumReply: boolean }
  >(mutation, { tenantId: opts.tenantId, id }, undefined, opts.tenantSlug, {
    tenantId: opts.tenantId,
    expectedSessionId: opts.expectedSessionId
  });

  return data.deleteForumReply;
}

export async function restoreForumReply(
  id: string,
  opts: GqlOpts = {}
): Promise<boolean> {
  const mutation = `
    mutation RestoreForumReply($tenantId: UUID, $id: UUID!) {
      restoreForumReply(tenantId: $tenantId, id: $id)
    }
  `;

  const data = await graphqlRequest<
    { tenantId?: string | null; id: string },
    { restoreForumReply: boolean }
  >(mutation, { tenantId: opts.tenantId, id }, undefined, opts.tenantSlug, {
    tenantId: opts.tenantId,
    expectedSessionId: opts.expectedSessionId
  });

  return data.restoreForumReply;
}

export async function approveForumReply(
  replyId: string,
  topicId: string,
  opts: GqlOpts = {}
): Promise<boolean> {
  const mutation = `
    mutation ApproveForumReply($tenantId: UUID, $replyId: UUID!, $topicId: UUID!) {
      approveForumReply(tenantId: $tenantId, replyId: $replyId, topicId: $topicId)
    }
  `;

  const data = await graphqlRequest<
    { tenantId?: string | null; replyId: string; topicId: string },
    { approveForumReply: boolean }
  >(
    mutation,
    { tenantId: opts.tenantId, replyId, topicId },
    undefined,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
  );

  return data.approveForumReply;
}

export async function rejectForumReply(
  replyId: string,
  topicId: string,
  opts: GqlOpts = {}
): Promise<boolean> {
  const mutation = `
    mutation RejectForumReply($tenantId: UUID, $replyId: UUID!, $topicId: UUID!) {
      rejectForumReply(tenantId: $tenantId, replyId: $replyId, topicId: $topicId)
    }
  `;

  const data = await graphqlRequest<
    { tenantId?: string | null; replyId: string; topicId: string },
    { rejectForumReply: boolean }
  >(
    mutation,
    { tenantId: opts.tenantId, replyId, topicId },
    undefined,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
  );

  return data.rejectForumReply;
}

export interface ForumCategoryVisuals {
  tenantId: string;
  categoryId: string;
  imageMediaId: string | null;
  coverMediaId: string | null;
  revision: string;
  canEdit: boolean;
  canChoose: boolean;
  canPreview: boolean;
}

function validateForumCategoryVisuals(
  value: ForumCategoryVisuals,
  categoryId: string,
  tenantId?: string | null
) {
  if (
    !value ||
    value.categoryId !== categoryId ||
    (tenantId && value.tenantId !== tenantId) ||
    !/^(0|[1-9][0-9]{0,18})$/.test(value.revision)
  ) {
    throw new Error('Invalid category presentation receipt');
  }
  return value;
}

export async function readForumCategoryVisuals(
  categoryId: string,
  opts: GqlOpts
) {
  const data = await graphqlRequest<
    { tenantId?: string | null; categoryId: string },
    { forumCategoryVisuals: ForumCategoryVisuals }
  >(
    'query ForumCategoryVisuals($tenantId: UUID, $categoryId: UUID!) { forumCategoryVisuals(tenantId: $tenantId, categoryId: $categoryId) { tenantId categoryId imageMediaId coverMediaId revision canEdit canChoose canPreview } }',
    { tenantId: opts.tenantId, categoryId },
    undefined,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
  );
  return validateForumCategoryVisuals(
    data.forumCategoryVisuals,
    categoryId,
    opts.tenantId
  );
}

export async function saveForumCategoryVisuals(
  categoryId: string,
  baseline: ForumCategoryVisuals,
  imageMediaId: string | null,
  coverMediaId: string | null,
  opts: GqlOpts
) {
  const input = {
    expectedRevision: baseline.revision,
    imageMediaId,
    coverMediaId
  };
  const data = await graphqlRequest<
    { tenantId?: string | null; categoryId: string; input: typeof input },
    { setForumCategoryVisuals: ForumCategoryVisuals }
  >(
    'mutation SetForumCategoryVisuals($tenantId: UUID, $categoryId: UUID!, $input: SetForumCategoryVisualsInput!) { setForumCategoryVisuals(tenantId: $tenantId, categoryId: $categoryId, input: $input) { tenantId categoryId imageMediaId coverMediaId revision canEdit canChoose canPreview } }',
    { tenantId: opts.tenantId, categoryId, input },
    undefined,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
  );
  const receipt = validateForumCategoryVisuals(
    data.setForumCategoryVisuals,
    categoryId,
    opts.tenantId
  );
  if (
    receipt.imageMediaId !== imageMediaId ||
    receipt.coverMediaId !== coverMediaId
  ) {
    throw new Error('Category presentation saved state could not be confirmed');
  }
  return receipt;
}
