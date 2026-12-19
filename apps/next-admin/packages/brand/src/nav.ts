import type { NavItem } from '@/types';

export const navItems: NavItem[] = [
  {
    title: 'Brands',
    url: '/dashboard/brands',
    i18nKey: 'brands',
    group: 'modulePlugins',
    icon: 'product',
    access: { role: 'manager' }
  }
];
