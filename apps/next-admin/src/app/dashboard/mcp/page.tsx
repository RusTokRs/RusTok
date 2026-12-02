import { Suspense } from 'react';

import { McpAdminClient } from '@/modules/mcp-admin-client';
import { PageContainer } from '@/widgets/app-shell';

export const metadata = {
  title: 'Dashboard: MCP'
};

export default function McpPage() {

  return (
    <PageContainer
      scrollable
      pageTitle='MCP'
      pageDescription='Manage MCP clients, token policies, audit events, and Alloy scaffold drafts'
    >
      <Suspense fallback={<div>Loading MCP control plane...</div>}>
        <McpAdminClient />
      </Suspense>
    </PageContainer>
  );
}
