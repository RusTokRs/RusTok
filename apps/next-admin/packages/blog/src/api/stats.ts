import { graphqlRequest } from '@/lib/graphql';

// ---------- GqlOpts ----------

export interface StatsGqlOpts {
  expectedSessionId?: string | null;
  tenantSlug?: string | null;
  tenantId?: string | null;
}

// ---------- Types ----------

export interface BlogStats {
  total: number;
  draft: number;
  published: number;
  archived: number;
}

interface BlogStatsQueryResponse {
  blogStats: BlogStats;
}

// ---------- API functions ----------

export const BLOG_STATS_QUERY = `
query BlogAdminStats($tenantId: UUID!) {
  blogStats(tenantId: $tenantId) {
    total
    draft
    published
    archived
  }
}
`;

export async function fetchBlogStats(
  opts: StatsGqlOpts = {}
): Promise<BlogStats> {
  if (!opts.expectedSessionId || !opts.tenantSlug || !opts.tenantId) {
    throw new Error('Sign in again to view blog statistics.');
  }

  const data = await graphqlRequest<
    { tenantId: string },
    BlogStatsQueryResponse
  >(
    BLOG_STATS_QUERY,
    { tenantId: opts.tenantId },
    undefined,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
  );

  return data.blogStats;
}
