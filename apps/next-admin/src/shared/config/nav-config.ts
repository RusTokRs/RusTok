import { NavItem } from '@/types';
import { getAdminNavItems } from '@/modules';

const coreNavItems: NavItem[] = [
  {
    title: 'Dashboard',
    url: '/dashboard',
    i18nKey: 'dashboard',
    group: 'overview',
    icon: 'dashboard',
    isActive: false,
    shortcut: ['d', 'd'],
    items: []
  },
  {
    title: 'Platform',
    url: '#',
    i18nKey: 'platform',
    group: 'management',
    icon: 'modules',
    isActive: false,
    items: [
      {
        title: 'Modules',
        url: '/dashboard/modules',
        i18nKey: 'modules',
        shortcut: ['g', 'm'],
        access: { role: 'admin' }
      }
    ]
  },
  {
    title: 'Operations',
    url: '#',
    i18nKey: 'operations',
    group: 'management',
    icon: 'settings',
    isActive: false,
    items: [
      {
        title: 'Design System',
        url: '/dashboard/design-system',
        i18nKey: 'designSystem',
        shortcut: ['d', 's'],
        access: { role: 'admin' }
      }
    ]
  }
];

export const navItems: NavItem[] = [...coreNavItems, ...getAdminNavItems()];
