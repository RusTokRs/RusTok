import type { NavItem } from '@/types';

export const eventsNavItems: NavItem[] = [
  {
    title: 'Infrastructure',
    url: '#',
    icon: 'dashboard',
    isActive: false,
    items: [
      {
        title: 'Events',
        url: '/dashboard/events'
      }
    ],
    access: { role: 'admin' }
  }
];
