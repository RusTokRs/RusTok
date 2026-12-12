import type { NavItem } from '@/types';
import { RBAC_ROLES_PATH } from '@/shared/lib/rbac-history-route';

export const rbacNavItems: NavItem[] = [
  {
    title: 'Access Control',
    url: '#',
    icon: 'modules',
    group: 'management',
    isActive: false,
    items: [
      {
        title: 'Roles & Permissions',
        i18nKey: 'roles',
        url: RBAC_ROLES_PATH,
        shortcut: ['r', 'p']
      }
    ],
    access: { capability: 'rbac.read' }
  }
];
