import type { NavItem } from '@/types';

export const workflowNavItems: NavItem[] = [
  {
    title: 'Workflows',
    url: '#',
    i18nKey: 'workflows',
    group: 'modulePlugins',
    icon: 'workflow',
    isActive: false,
    items: [
      {
        title: 'All Workflows',
        url: '/dashboard/workflows',
        i18nKey: 'allWorkflows',
        shortcut: ['w', 'l']
      }
    ]
  }
];
