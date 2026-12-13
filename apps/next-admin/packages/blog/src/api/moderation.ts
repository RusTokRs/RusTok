import { graphqlRequest } from '@/lib/graphql';
import type { GqlOpts } from './posts';
import { isDurablePostRejection } from '../model/creation-journal';

export type BlogModerationStatus = 'APPROVED' | 'SPAM' | 'TRASH';

export interface BlogModerationComment {
  id: string;
  revision: string;
  effectiveLocale: string;
  authorId: string | null;
  contentPreview: string;
  status: string;
  parentCommentId: string | null;
  createdAt: string;
}

export interface BlogModerationPage {
  items: BlogModerationComment[];
  total: number;
}

const COMMENTS_QUERY = `
query BlogModerationComments($postId: UUID!, $locale: String, $page: Int!, $perPage: Int!) {
  post(id: $postId, locale: $locale) {
    moderationComments(locale: $locale, page: $page, perPage: $perPage) {
      total
      items { id revision effectiveLocale authorId contentPreview status parentCommentId createdAt }
    }
  }
}
`;

const MODERATE_COMMENT_MUTATION = `
mutation ModerateBlogComment($id: UUID!, $commandId: UUID!, $expectedRevision: String!, $status: BlogCommentModerationStatus!, $locale: String) {
  moderateComment(id: $id, commandId: $commandId, expectedRevision: $expectedRevision, status: $status, locale: $locale)
}
`;

export async function listBlogModerationComments(
  postId: string,
  locale: string,
  page: number,
  perPage: number,
  opts: GqlOpts
): Promise<BlogModerationPage> {
  const response = await graphqlRequest<
    { postId: string; locale: string; page: number; perPage: number },
    { post: { moderationComments: BlogModerationPage } | null }
  >(
    COMMENTS_QUERY,
    {
      postId,
      locale,
      page: Math.max(1, page),
      perPage: Math.max(1, Math.min(perPage, 100))
    },
    undefined,
    opts.tenantSlug,
    { expectedSessionId: opts.expectedSessionId, locale: opts.locale }
  );
  if (!response.post)
    throw new Error('Blog post is unavailable for moderation');
  return response.post.moderationComments;
}

export interface ModerationInput {
  id: string;
  commandId: string;
  expectedRevision: string;
  status: BlogModerationStatus;
  locale: string;
}

export type ModerationOutcome = 'applied' | 'rejected' | 'stale_revision';

export async function moderateBlogComment(
  input: ModerationInput,
  opts: GqlOpts
): Promise<ModerationOutcome> {
  try {
    const response = await graphqlRequest<
      {
        id: string;
        commandId: string;
        expectedRevision: string;
        status: BlogModerationStatus;
        locale: string;
      },
      { moderateComment: boolean }
    >(MODERATE_COMMENT_MUTATION, input, undefined, opts.tenantSlug, {
      expectedSessionId: opts.expectedSessionId,
      locale: opts.locale
    });
    if (response.moderateComment !== true) {
      throw new Error('Blog comment moderation outcome is unknown');
    }
    return 'applied';
  } catch (error) {
    if (isDurablePostRejection(error)) {
      if (
        typeof error === 'object' &&
        error !== null &&
        'code' in error &&
        error.code === 'comments.moderation_stale_revision'
      )
        return 'stale_revision';
      return 'rejected';
    }
    throw error;
  }
}
