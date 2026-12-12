import { graphqlRequest } from '@/shared/api/graphql';
import type { DashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';

export function requestInUsersScope<V, T>(
  scope: DashboardSessionScope,
  document: string,
  variables?: V
) {
  return graphqlRequest<V, T>(
    document,
    variables,
    undefined,
    scope.tenantSlug,
    { tenantId: scope.tenantId, expectedSessionId: scope.sessionId }
  );
}
