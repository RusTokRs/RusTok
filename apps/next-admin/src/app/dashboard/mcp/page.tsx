import { McpWorkspace } from '@rustok/mcp-admin/workspace';
import { PageContainer } from '@/widgets/app-shell';

export const metadata = { title: 'Dashboard: MCP' };

export default function McpPage() {
  return (
    <PageContainer scrollable>
      <McpWorkspace />
    </PageContainer>
  );
}
