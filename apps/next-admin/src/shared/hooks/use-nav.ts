'use client';
import { useMemo } from 'react';
import { useSession } from 'next-auth/react';
import type { NavItem } from '@/types';
import { filterNavItems } from '@/shared/config/nav-policy';
import { useEnabledModules } from './use-enabled-modules';
import { useAdminCapabilityDecisions } from '@/shared/lib/admin-capability-access';
import { useRbacReadAccess } from '@/shared/lib/rbac-read-access';

export function useFilteredNavItems(items: NavItem[]) {
  const { data: session } = useSession();
  const role = session?.user?.role;
  const enabledModules = useEnabledModules();
  const rbacReadAllowed = useRbacReadAccess().status === 'allowed';

  const decisions = useAdminCapabilityDecisions();

  return useMemo(() => {
    const allowed = new Set<string>();
    if (rbacReadAllowed) allowed.add('rbac.read');
    for (const [id, decision] of decisions) {
      if (decision.status === 'allowed') allowed.add(id);
    }
    return filterNavItems(items, role, enabledModules, allowed);
  }, [enabledModules, items, role, rbacReadAllowed, decisions]);
}
