'use client';

import {
  TranslationAdminPage,
  type TranslationAdminPageProps
} from '@rustok/translation-admin';
import { graphqlRequest } from '@/shared/api/graphql';
import { useDashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';

type TranslationAdminClientProps = Omit<
  TranslationAdminPageProps,
  'graphql' | 'tenantId' | 'tenantSlug' | 'expectedSessionId'
>;

export function TranslationAdminClient(props: TranslationAdminClientProps) {
  const { scope, graphqlScope, loading } = useDashboardSessionScope();
  if (loading) return <p role='status'>Loading…</p>;
  if (!graphqlScope) return <p role='alert'>Sign in to continue.</p>;
  return (
    <TranslationAdminPage
      key={scope?.key}
      {...props}
      {...graphqlScope}
      graphql={graphqlRequest}
    />
  );
}
