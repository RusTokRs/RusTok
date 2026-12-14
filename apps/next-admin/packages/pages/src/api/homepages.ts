import { graphqlRequest } from '@/lib/graphql';
import type { GqlOpts } from './pages';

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
  const result = await graphqlRequest<undefined, { pagesHomepageChannels: HomepageChannel[] }>(
    `query PagesHomepageChannels {
      pagesHomepageChannels {
        id name slug targets { id targetType label isWeb supportsPages }
      }
    }`,
    undefined, undefined, opts.tenantSlug, access(opts)
  );
  return result.pagesHomepageChannels;
}

function scopedWorkspace(workspace: HomepageWorkspace, scope: HomepageScope) {
  if (!workspace || workspace.channelId !== scope.channelId || workspace.targetId !== scope.targetId) {
    throw new Error('Pages returned an unexpected homepage scope.');
  }
  return workspace;
}

export async function getHomepageWorkspace(scope: HomepageScope, opts: GqlOpts) {
  const result = await graphqlRequest<HomepageScope, { pagesHomepageWorkspace: HomepageWorkspace }>(
    `query PagesHomepageWorkspace($channelId: UUID!, $targetId: UUID) {
      pagesHomepageWorkspace(channelId: $channelId, targetId: $targetId) { ${WORKSPACE} }
    }`,
    scope, undefined, opts.tenantSlug, access(opts)
  );
  return scopedWorkspace(result.pagesHomepageWorkspace, scope);
}

export async function setHomepageAssignment(input: HomepageWrite, opts: GqlOpts) {
  const result = await graphqlRequest<{ input: HomepageWrite }, { setPagesHomepageAssignment: HomepageWorkspace }>(
    `mutation SetPagesHomepageAssignment($input: SetPagesHomepageAssignmentInput!) {
      setPagesHomepageAssignment(input: $input) { ${WORKSPACE} }
    }`,
    { input }, undefined, opts.tenantSlug, access(opts)
  );
  return scopedWorkspace(result.setPagesHomepageAssignment, input);
}
