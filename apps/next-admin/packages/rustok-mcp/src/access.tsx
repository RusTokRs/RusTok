'use client';

import { AdminCapabilityAccessProvider } from '@/shared/lib/admin-capability-access';
import { graphqlRequest } from '@/shared/api/graphql';
import type { DashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';
import { mcpAdminCapability } from './nav';

const CAPABILITIES = [mcpAdminCapability] as const;

async function load(scope: DashboardSessionScope) {
  const data = await graphqlRequest<undefined, { mcpAdminAvailable: boolean }>(
    'query McpAdminAccess { mcpAdminAvailable }',
    undefined,
    null,
    scope.tenantSlug,
    { tenantId: scope.tenantId, expectedSessionId: scope.sessionId }
  );
  return { [mcpAdminCapability]: data.mcpAdminAvailable };
}

export function McpAdminAccessProvider({
  children
}: {
  children: React.ReactNode;
}) {
  return (
    <AdminCapabilityAccessProvider capabilities={CAPABILITIES} load={load}>
      {children}
    </AdminCapabilityAccessProvider>
  );
}
