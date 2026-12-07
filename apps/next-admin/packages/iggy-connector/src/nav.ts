import type { NavItem } from '@/types';

export const iggyConnectorNavItems: NavItem[] = [
  {
    title: 'Iggy Connector',
    url: '/dashboard/iggy-connector',
    icon: 'dashboard',
    isActive: false,
    moduleSlug: 'events',
    access: { role: 'admin' }
  }
];
