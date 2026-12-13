import type { NavItem } from '@/types';

export const navItems: NavItem[] = [
  {
    title: 'Bundles',
    url: '/dashboard/bundles',
    i18nKey: 'bundles',
    group: 'modulePlugins',
    icon: 'product',
    access: { role: 'manager' }
  }
];
