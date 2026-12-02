'use client';

import { McpAdminPage, type McpAdminPageProps } from '@rustok/mcp-admin';
import { graphqlRequest } from '@/shared/api/graphql';
import { useDashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';

type McpAdminClientProps = Omit<McpAdminPageProps, 'graphql' | 'tenantId' | 'tenantSlug' | 'expectedSessionId'>;

export function McpAdminClient(props: McpAdminClientProps) {
  const { scope, graphqlScope, loading } = useDashboardSessionScope();
  if (loading) return <p role='status'>Loading…</p>;
  if (!graphqlScope) return <p role='alert'>Sign in to continue.</p>;
  return <McpAdminPage key={scope?.key} {...props} {...graphqlScope} graphql={graphqlRequest} />;
}
