import type { NavItem } from '@/types';

export const usersDirectoryCapability = 'auth.users.directory';

export const authNavItems: NavItem[] = [
  {
    title: 'Access',
    url: '#',
    i18nKey: 'access',
    group: 'management',
    icon: 'users',
    items: [
      {
        title: 'Users',
        url: '/dashboard/users',
        i18nKey: 'users',
        shortcut: ['u', 'u'],
        access: { capability: usersDirectoryCapability }
      }
    ]
  },
  {
    title: 'App Connections',
    url: '/dashboard/apps',
    i18nKey: 'appConnections',
    group: 'management',
    icon: 'modules',
    shortcut: ['a', 'a'],
    access: { role: 'admin' }
  },
  {
    title: 'Account',
    url: '#',
    i18nKey: 'account',
    group: 'account',
    icon: 'account',
    items: [
      {
        title: 'Profile',
        url: '/dashboard/profile',
        i18nKey: 'profile',
        icon: 'profile',
        shortcut: ['m', 'm']
      }
    ]
  }
];
