import type { NavItem } from '@/types';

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
        url: '/dashboard/roles',
        shortcut: ['r', 'p']
      }
    ],
    access: { capability: 'rbac.read' }
  }
];
