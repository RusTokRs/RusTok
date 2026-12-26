import { graphqlRequest } from '@/lib/graphql';
import type { GqlOpts } from './pages';
import {
  homepageOperationKey,
  homepageOperationSlot,
  clearHomepageOperation
} from './homepage-retry-identity';

export interface HomepageTarget {
  id: string;
  targetType: string;
  label: string;
  isWeb: boolean;
  supportsPages: boolean;
}

export interface HomepageChannel {
  id: string;
  name: string;
  slug: string;
  targets: HomepageTarget[];
}

export interface HomepageScope {
  channelId: string;
  targetId: string | null;
}

export interface HomepageWorkspace extends HomepageScope {
  revision: number;
  locales: string[];
  sections: { key: string }[];
  assignments: {
    locale: string;
    section: string;
    pageId: string | null;
    inheritedPageId: string | null;
  }[];
}

interface HomepageWrite extends HomepageScope {
  expectedRevision: number;
  locale: string;
  section: string;
  pageId: string | null;
}

const WORKSPACE = `
  channelId targetId revision locales
  sections { key }
  assignments { locale section pageId inheritedPageId }
`;

function access(opts: GqlOpts) {
  if (!opts.expectedSessionId || !opts.tenantSlug || !opts.tenantId) {
    throw new Error('Missing authenticated Pages workspace context.');
  }
  return {
    tenantId: opts.tenantId,
    expectedSessionId: opts.expectedSessionId
  };
}

export async function getHomepageChannels(opts: GqlOpts) {
  const result = await graphqlRequest<
    undefined,
    { pagesHomepageChannels: HomepageChannel[] }
  >(
    `query PagesHomepageChannels {
      pagesHomepageChannels {
        id name slug targets { id targetType label isWeb supportsPages }
      }
    }`,
    undefined,
    undefined,
    opts.tenantSlug,
    access(opts)
  );
  return result.pagesHomepageChannels;
}

function scopedWorkspace<T extends HomepageScope>(
  workspace: T,
  scope: HomepageScope
) {
  if (
    !workspace ||
    workspace.channelId !== scope.channelId ||
    workspace.targetId !== scope.targetId
  ) {
    throw new Error('Pages returned an unexpected homepage scope.');
  }
  return workspace;
}

export async function getHomepageWorkspace(
  scope: HomepageScope,
  opts: GqlOpts
) {
  const result = await graphqlRequest<
    HomepageScope,
    { pagesHomepageWorkspace: HomepageWorkspace }
  >(
    `query PagesHomepageWorkspace($channelId: UUID!, $targetId: UUID) {
      pagesHomepageWorkspace(channelId: $channelId, targetId: $targetId) { ${WORKSPACE} }
    }`,
    scope,
    undefined,
    opts.tenantSlug,
    access(opts)
  );
  return scopedWorkspace(result.pagesHomepageWorkspace, scope);
}

export async function setHomepageAssignment(
  input: HomepageWrite,
  opts: GqlOpts
) {
  const slot = homepageOperationSlot(
    opts.expectedSessionId,
    opts.tenantId ?? opts.tenantSlug,
    'assignment'
  );
  const intent = JSON.stringify([
    input.channelId,
    input.targetId,
    input.expectedRevision,
    input.locale,
    input.section,
    input.pageId
  ]);
  const idempotencyKey = homepageOperationKey(slot, intent);
  const result = await graphqlRequest<
    { input: HomepageWrite & { idempotencyKey: string } },
    { setPagesHomepageAssignment: HomepageWorkspace }
  >(
    `mutation SetPagesHomepageAssignment($input: SetPagesHomepageAssignmentInput!) {
      setPagesHomepageAssignment(input: $input) { ${WORKSPACE} }
    }`,
    { input: { ...input, idempotencyKey } },
    undefined,
    opts.tenantSlug,
    access(opts)
  );
  const workspace = scopedWorkspace(result.setPagesHomepageAssignment, input);
  if (
    workspace.revision < input.expectedRevision ||
    workspace.revision > input.expectedRevision + 1 ||
    !workspace.assignments.some(
      (row) =>
        row.locale === input.locale &&
        row.section === input.section &&
        row.pageId === input.pageId
    )
  ) {
    throw new Error('Pages returned an unexpected homepage command result.');
  }
  clearHomepageOperation(slot, idempotencyKey);
  return workspace;
}

export interface HomepageWebRouting extends HomepageScope {
  revision: number;
  canEditRouting: boolean;
  canEditShopUrls: boolean;
  canEditBlogSegment: boolean;
  canEditForumSegment: boolean;
  hideLocalePrefix: boolean | null;
  inheritedHideLocalePrefix: boolean;
  routes: {
    locale: string;
    segment: string | null;
    inheritedSegment: string;
    explicitBlogSegment: string | null;
    effectiveBlogSegment: string;
    explicitForumSegment: string | null;
    effectiveForumSegment: string;
  }[];
}

interface HomepageWebRoutingWrite extends HomepageScope {
  expectedRevision: number;
  locale: string;
  segment?: string | null;
  blogSegment?: string;
  forumSegment?: string;
  hideLocalePrefix: boolean | null;
}

const WEB_ROUTING = `
  channelId targetId revision canEditRouting canEditShopUrls canEditBlogSegment canEditForumSegment hideLocalePrefix inheritedHideLocalePrefix
  routes { locale segment inheritedSegment explicitBlogSegment effectiveBlogSegment explicitForumSegment effectiveForumSegment }
`;

export async function getHomepageWebRouting(
  scope: HomepageScope,
  opts: GqlOpts
) {
  const result = await graphqlRequest<
    HomepageScope,
    { pagesHomepageWebRouting: HomepageWebRouting }
  >(
    `query PagesHomepageWebRouting($channelId: UUID!, $targetId: UUID) {
      pagesHomepageWebRouting(channelId: $channelId, targetId: $targetId) { ${WEB_ROUTING} }
    }`,
    scope,
    undefined,
    opts.tenantSlug,
    access(opts)
  );
  return scopedWorkspace(result.pagesHomepageWebRouting, scope);
}

export async function setHomepageWebRouting(
  input: HomepageWebRoutingWrite,
  opts: GqlOpts
) {
  const slot = homepageOperationSlot(
    opts.expectedSessionId,
    opts.tenantId ?? opts.tenantSlug,
    'web-routing'
  );
  const intent = JSON.stringify([
    input.channelId,
    input.targetId,
    input.expectedRevision,
    input.locale,
    input.segment !== undefined,
    input.segment,
    input.blogSegment,
    input.forumSegment,
    input.hideLocalePrefix
  ]);
  const idempotencyKey = homepageOperationKey(slot, intent);
  const result = await graphqlRequest<
    { input: HomepageWebRoutingWrite & { idempotencyKey: string } },
    { setPagesHomepageWebRouting: HomepageWebRouting }
  >(
    `mutation SetPagesHomepageWebRouting($input: SetPagesHomepageWebRoutingInput!) {
      setPagesHomepageWebRouting(input: $input) { ${WEB_ROUTING} }
    }`,
    { input: { ...input, idempotencyKey } },
    undefined,
    opts.tenantSlug,
    access(opts)
  );
  const workspace = scopedWorkspace(result.setPagesHomepageWebRouting, input);
  if (
    workspace.revision < input.expectedRevision ||
    workspace.revision > input.expectedRevision + 1 ||
    workspace.hideLocalePrefix !== input.hideLocalePrefix ||
    !workspace.routes.some((row) => row.locale === input.locale)
  ) {
    throw new Error('Pages returned an unexpected Web-routing command result.');
  }
  clearHomepageOperation(slot, idempotencyKey);
  return workspace;
}

export interface HomepagePageOption {
  id: string;
  title: string | null;
  slug: string | null;
}

interface HomepagePageOptionsQuery {
  channelId: string;
  locale: string;
  search?: string;
  offset?: number;
  includePageIds?: string[];
}

export async function getHomepagePageOptions(
  input: HomepagePageOptionsQuery,
  opts: GqlOpts
) {
  const result = await graphqlRequest<
    HomepagePageOptionsQuery,
    {
      pagesHomepagePageOptions: {
        options: HomepagePageOption[];
        included: HomepagePageOption[];
        nextOffset: number | null;
      };
    }
  >(
    `query PagesHomepagePageOptions($channelId: UUID!, $locale: String!, $search: String, $offset: Int, $includePageIds: [UUID!]) {
      pagesHomepagePageOptions(channelId: $channelId, locale: $locale, search: $search, offset: $offset, includePageIds: $includePageIds) {
        options { id title slug }
        included { id title slug }
        nextOffset
      }
    }`,
    input,
    undefined,
    opts.tenantSlug,
    access(opts)
  );
  const page = result.pagesHomepagePageOptions;
  if (
    !page ||
    !Array.isArray(page.options) ||
    !Array.isArray(page.included) ||
    (page.nextOffset !== null &&
      (!Number.isInteger(page.nextOffset) ||
        page.nextOffset <= (input.offset ?? 0)))
  ) {
    throw new Error('Invalid homepage page options projection.');
  }
  return page;
}
