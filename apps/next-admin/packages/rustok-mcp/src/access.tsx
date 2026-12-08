'use client';

import { AdminCapabilityAccessProvider } from '@/shared/lib/admin-capability-access';
import { mcpAdminCapability } from './nav';

export function McpAdminAccessProvider({ children }: { children: React.ReactNode }) {
  return (
    <AdminCapabilityAccessProvider
      capability={mcpAdminCapability}
      query='query McpAdminAccess { mcpAdminAvailable }'
      field='mcpAdminAvailable'
    >
      {children}
    </AdminCapabilityAccessProvider>
  );
}
