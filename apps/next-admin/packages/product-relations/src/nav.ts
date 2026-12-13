import type { NavItem } from '@/types';

export const navItems: NavItem[] = [
  {
    title: 'Product Relations',
    url: '/dashboard/product-relations',
    group: 'modulePlugins',
    icon: 'product',
    access: { role: 'manager' }
  }
];
