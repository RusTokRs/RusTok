import type { NavItem } from '@/types';

export const automationNavItems: NavItem[] = [
  {
    title: 'Automation',
    url: '#',
    i18nKey: 'automation',
    group: 'modulePlugins',
    icon: 'workflow',
    isActive: false,
    items: [
      {
        title: 'Scenarios',
        url: '/dashboard/automation',
        i18nKey: 'scenarios',
        shortcut: ['a', 'l']
      },
      {
        title: 'New scenario',
        url: '/dashboard/automation/new',
        i18nKey: 'newWorkflow',
        shortcut: ['w', 'n']
      },
      {
        title: 'Templates',
        url: '/dashboard/automation/templates',
        i18nKey: 'automationTemplates'
      }
    ]
  }
];
