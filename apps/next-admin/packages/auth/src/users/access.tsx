'use client';

import {
  AdminCapabilityAccessProvider,
  useAdminCapabilityDecisions
} from '@/shared/lib/admin-capability-access';
import { useIsModuleEnabled } from '@/shared/hooks/use-enabled-modules';
import type { DashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';
import { usersDirectoryCapability } from '../nav';
import { loadUserDirectoryAccess } from './api/creation';

const LIST = 'auth.users.list';
const CREATE = 'auth.users.create';
const MANAGE = 'auth.users.manage';
const CAPABILITIES = [usersDirectoryCapability, LIST, CREATE, MANAGE] as const;

async function load(scope: DashboardSessionScope) {
  const { canList, canCreate, canManage } =
    await loadUserDirectoryAccess(scope);
  return {
    [usersDirectoryCapability]: canList || canCreate,
    [LIST]: canList,
    [CREATE]: canCreate,
    [MANAGE]: canManage
  };
}

export function UsersAccessProvider({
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

export function useUsersAccess() {
  const decisions = useAdminCapabilityDecisions();
  const enabled = useIsModuleEnabled('auth');
  const route = enabled ? decisions.get(usersDirectoryCapability) : undefined;
  const allowed = (key: string) =>
    enabled && decisions.get(key)?.status === 'allowed';
  return {
    status: route?.status ?? 'denied',
    retry: route?.retry,
    canList: allowed(LIST),
    canCreate: allowed(CREATE),
    canManage: allowed(MANAGE)
  };
}
