'use client';

import type { DashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';
import { AdminCapabilityAccessProvider } from '@/shared/lib/admin-capability-access';
import { hasRootAccess } from './api';
import { rootTenantCapability } from './capability';

const capabilities = [rootTenantCapability] as const;

async function load(scope: DashboardSessionScope) {
  return { [rootTenantCapability]: await hasRootAccess(scope) };
}

export function RootTenantAccessProvider({
  eligible,
  children
}: {
  eligible: boolean;
  children: React.ReactNode;
}) {
  if (!eligible) return children;
  return (
    <AdminCapabilityAccessProvider capabilities={capabilities} load={load}>
      {children}
    </AdminCapabilityAccessProvider>
  );
}
