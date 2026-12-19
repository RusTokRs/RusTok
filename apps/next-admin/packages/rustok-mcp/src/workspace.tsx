'use client';

import { McpAdminPage } from './index';
import { mcpAdminCapability } from './nav';
import { graphqlRequest } from '@/shared/api/graphql';
import { useDashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';
import { useAdminCapabilityDecisions } from '@/shared/lib/admin-capability-access';
import { ModuleUnavailable } from '@/shared/ui/module-unavailable';

export function McpWorkspace() {
  const decision = useAdminCapabilityDecisions().get(mcpAdminCapability);
  const { scope, graphqlScope } = useDashboardSessionScope();
  if (decision?.status === 'pending')
    return <p role='status'>Loading MCP access…</p>;
  if (decision?.status === 'unavailable') {
    return (
      <div role='alert'>
        <p>Could not check MCP access.</p>
        <button type='button' className='underline' onClick={decision.retry}>
          Retry
        </button>
      </div>
    );
  }
  if (decision?.status !== 'allowed' || !scope || !graphqlScope) {
    return (
      <ModuleUnavailable
        title='MCP administration unavailable'
        description='This workspace requires the MCP management capability.'
      />
    );
  }
  return (
    <McpAdminPage key={scope.key} {...graphqlScope} graphql={graphqlRequest} />
  );
}
