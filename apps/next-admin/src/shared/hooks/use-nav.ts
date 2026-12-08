'use client';
import { useMemo } from 'react';
import { useSession } from 'next-auth/react';
import type { NavItem } from '@/types';
import { filterNavItems } from '@/shared/config/nav-policy';
import { useEnabledModules } from './use-enabled-modules';
import { useRbacReadAccess } from '@/shared/lib/rbac-read-access';

export function useFilteredNavItems(items: NavItem[]) {
  const { data: session } = useSession();
  const role = session?.user?.role;
  const enabledModules = useEnabledModules();
  const rbacReadAllowed = useRbacReadAccess().status === 'allowed';

  return useMemo(
    () => filterNavItems(items, role, enabledModules, rbacReadAllowed),
    [enabledModules, items, role, rbacReadAllowed]
  );
}
