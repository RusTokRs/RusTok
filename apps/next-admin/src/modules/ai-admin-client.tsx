'use client';

import { AiAdminPage, type AiAdminPageProps } from '@rustok/ai-admin';
import { graphqlRequest } from '@/shared/api/graphql';
import { useDashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';

export function AiAdminClient({ section }: Pick<AiAdminPageProps, 'section'>) {
  const { graphqlScope, scope, loading } = useDashboardSessionScope();
  if (loading) return <p role='status'>Loading AI workspace…</p>;
  if (!graphqlScope)
    return <p role='alert'>Sign in to open the AI workspace.</p>;
  return (
    <AiAdminPage
      key={scope?.key}
      {...graphqlScope}
      section={section}
      graphql={graphqlRequest}
    />
  );
}
